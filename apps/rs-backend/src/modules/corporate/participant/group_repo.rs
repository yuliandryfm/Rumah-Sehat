//! Satu-satunya tempat SQL grup peserta perusahaan (CR-051 P3, US-1919): `corporate_participant_group` (M) dan
//! `corporate_participant_group_member` (M), migrasi `20261207300000`. Semua pembacaan dan penulisan HR memfilter
//! `corporate_client_id` perusahaan sesi (ADR-028 butir 1) dan baris yang belum dihapus lunak (ADR-003, KU-04);
//! [`group_owner`], [`participant_owners`], dan [`group_by_id_any_company`] hanya untuk pemeriksaan kepemilikan kedua
//! (`authz::corporate_object`) dan keputusan kiriman ulang KU-05. FK komposit tenant di database menolak keanggotaan
//! lintas perusahaan bila filter aplikasi terlewat. Tanpa DELETE.

use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Nama constraint yang dipetakan ke galat (nama ganda `3128`, KEPUTUSAN-1424; kiriman ulang KU-05).
pub(super) const PK: &str = "pk_corporate_participant_group";
pub(super) const UNIQUE_NAME: &str = "uqp_corporate_participant_group_corporate_client_id_name";

/// Satu grup aktif milik perusahaan pemanggil beserta jumlah anggota aktifnya (US-1919 AC1).
pub(super) struct GroupRow {
    pub(super) id: Uuid,
    pub(super) name: String,
    pub(super) version: i32,
    pub(super) member_count: i64,
    pub(super) created_at: OffsetDateTime,
    pub(super) updated_at: OffsetDateTime,
}

/// Grup dengan ID tertentu di perusahaan mana pun (keputusan kiriman ulang KU-05; isinya tidak pernah dikirim ke
/// pemanggil perusahaan lain).
pub(super) struct AnyGroup {
    pub(super) corporate_client_id: Uuid,
    pub(super) deleted: bool,
    pub(super) name: String,
}

/// Grup aktif perusahaan `client_id`, urut nama (tanpa beda huruf) lalu ID, sesudah kursor `after`.
pub(super) async fn list(
    pool: &PgPool,
    client_id: Uuid,
    after: Option<(String, Uuid)>,
    limit: i64,
) -> Result<Vec<GroupRow>, sqlx::Error> {
    let (after_name, after_id) = match &after {
        Some((n, i)) => (Some(n.as_str()), Some(*i)),
        None => (None, None),
    };
    sqlx::query_as!(
        GroupRow,
        r#"SELECT g.id, g.name, g.version, g.created_at, g.updated_at,
                  (SELECT count(*) FROM app.corporate_participant_group_member m
                     JOIN app.corporate_participant p
                       ON p.id = m.corporate_participant_id AND p.corporate_client_id = m.corporate_client_id
                          AND p.deleted_at IS NULL
                    WHERE m.corporate_participant_group_id = g.id AND m.corporate_client_id = g.corporate_client_id
                      AND m.deleted_at IS NULL) AS "member_count!"
           FROM app.corporate_participant_group g
           WHERE g.corporate_client_id = $1 AND g.deleted_at IS NULL
             AND ($2::text IS NULL OR $3::uuid IS NULL OR (lower(g.name), g.id) > ($2, $3))
           ORDER BY lower(g.name), g.id
           LIMIT $4"#,
        client_id,
        after_name,
        after_id,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Kunci urut `lower(name)` grup kursor `id` milik `client_id` (termasuk yang sudah dihapus, supaya halaman berikutnya
/// tetap dapat dibaca); `None` bila bukan miliknya.
pub(super) async fn cursor_key(
    pool: &PgPool,
    client_id: Uuid,
    id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT lower(name) AS "k!" FROM app.corporate_participant_group
           WHERE id = $1 AND corporate_client_id = $2"#,
        id,
        client_id,
    )
    .fetch_optional(pool)
    .await
}

/// Perusahaan pemilik grup `id` (tanpa filter tenant; hanya untuk `authz::corporate_object`).
pub(super) async fn group_owner(pool: &PgPool, id: Uuid) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT corporate_client_id FROM app.corporate_participant_group WHERE id = $1",
        id,
    )
    .fetch_optional(pool)
    .await
}

/// Pemilik grup `ids` yang ada (tanpa filter tenant; hanya untuk `authz::corporate_object`): `(id, perusahaan)`.
pub(super) async fn group_owners(
    pool: &PgPool,
    ids: &[Uuid],
) -> Result<Vec<(Uuid, Uuid)>, sqlx::Error> {
    let rows = sqlx::query!(
        "SELECT id, corporate_client_id FROM app.corporate_participant_group WHERE id = ANY($1)",
        ids,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| (r.id, r.corporate_client_id))
        .collect())
}

/// Mengunci (`FOR UPDATE`) grup aktif `id` milik `client_id`; mengembalikan `(nama, versi)`.
pub(super) async fn lock_group(
    conn: &mut PgConnection,
    client_id: Uuid,
    id: Uuid,
) -> Result<Option<(String, i32)>, sqlx::Error> {
    let r = sqlx::query!(
        r#"SELECT name, version FROM app.corporate_participant_group
           WHERE id = $1 AND corporate_client_id = $2 AND deleted_at IS NULL
           FOR UPDATE"#,
        id,
        client_id,
    )
    .fetch_optional(conn)
    .await?;
    Ok(r.map(|r| (r.name, r.version)))
}

/// Pemilik peserta `ids` yang ada (tanpa filter tenant; hanya untuk `authz::corporate_object`): `(id, perusahaan)`.
pub(super) async fn participant_owners(
    pool: &PgPool,
    ids: &[Uuid],
) -> Result<Vec<(Uuid, Uuid)>, sqlx::Error> {
    let rows = sqlx::query!(
        "SELECT id, corporate_client_id FROM app.corporate_participant WHERE id = ANY($1)",
        ids,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| (r.id, r.corporate_client_id))
        .collect())
}

/// Grup `id` di perusahaan mana pun, termasuk yang sudah dihapus (KU-05).
pub(super) async fn group_by_id_any_company(
    pool: &PgPool,
    id: Uuid,
) -> Result<Option<AnyGroup>, sqlx::Error> {
    sqlx::query_as!(
        AnyGroup,
        r#"SELECT corporate_client_id, deleted_at IS NOT NULL AS "deleted!", name
           FROM app.corporate_participant_group WHERE id = $1"#,
        id,
    )
    .fetch_optional(pool)
    .await
}

/// Grup aktif `id` milik `client_id` beserta jumlah anggota aktifnya.
pub(super) async fn find<'e, E>(
    executor: E,
    client_id: Uuid,
    id: Uuid,
) -> Result<Option<GroupRow>, sqlx::Error>
where
    E: sqlx::PgExecutor<'e>,
{
    sqlx::query_as!(
        GroupRow,
        r#"SELECT g.id, g.name, g.version, g.created_at, g.updated_at,
                  (SELECT count(*) FROM app.corporate_participant_group_member m
                     JOIN app.corporate_participant p
                       ON p.id = m.corporate_participant_id AND p.corporate_client_id = m.corporate_client_id
                          AND p.deleted_at IS NULL
                    WHERE m.corporate_participant_group_id = g.id AND m.corporate_client_id = g.corporate_client_id
                      AND m.deleted_at IS NULL) AS "member_count!"
           FROM app.corporate_participant_group g
           WHERE g.id = $1 AND g.corporate_client_id = $2 AND g.deleted_at IS NULL"#,
        id,
        client_id,
    )
    .fetch_optional(executor)
    .await
}

/// Mengunci (`FOR UPDATE`, urut ID) grup aktif `ids` milik `client_id`; mengembalikan `(id, versi)` yang terkunci. Grup
/// yang tidak ada, terhapus, atau milik perusahaan lain tidak ikut, sehingga jumlahnya kurang dari `ids`.
pub(super) async fn lock_groups(
    conn: &mut PgConnection,
    client_id: Uuid,
    ids: &[Uuid],
) -> Result<Vec<(Uuid, i32)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT id, version FROM app.corporate_participant_group
           WHERE corporate_client_id = $1 AND id = ANY($2) AND deleted_at IS NULL
           ORDER BY id
           FOR UPDATE"#,
        client_id,
        ids,
    )
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r.version)).collect())
}

/// Mengunci bersama (`FOR SHARE`, urut ID) peserta aktif `ids` milik `client_id`, supaya tidak terhapus di tengah
/// transaksi keanggotaan; mengembalikan ID yang terkunci.
pub(super) async fn lock_participants(
    conn: &mut PgConnection,
    client_id: Uuid,
    ids: &[Uuid],
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT id FROM app.corporate_participant
           WHERE corporate_client_id = $1 AND id = ANY($2) AND deleted_at IS NULL
           ORDER BY id
           FOR SHARE"#,
        client_id,
        ids,
    )
    .fetch_all(conn)
    .await
}

/// Benar bila nama `name` (tanpa beda huruf) sudah dipakai grup aktif lain (bukan `exclude_id`) di perusahaan yang sama.
pub(super) async fn name_taken(
    conn: &mut PgConnection,
    client_id: Uuid,
    exclude_id: Uuid,
    name: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM app.corporate_participant_group
             WHERE corporate_client_id = $1 AND deleted_at IS NULL AND id <> $2 AND lower(name) = lower($3)
           ) AS "taken!""#,
        client_id,
        exclude_id,
        name,
    )
    .fetch_one(conn)
    .await
}

/// Grup baru (versi 1, tanpa anggota) milik `client_id`, dibuat oleh `by`.
pub(super) async fn insert(
    conn: &mut PgConnection,
    id: Uuid,
    client_id: Uuid,
    by: Uuid,
    name: &str,
) -> Result<GroupRow, sqlx::Error> {
    sqlx::query_as!(
        GroupRow,
        r#"INSERT INTO app.corporate_participant_group (id, created_by, updated_by, corporate_client_id, name)
           VALUES ($1, $2, $2, $3, $4)
           RETURNING id, name, version, created_at, updated_at, 0::bigint AS "member_count!""#,
        id,
        by,
        client_id,
        name,
    )
    .fetch_one(conn)
    .await
}

/// Mengganti nama grup yang sudah dikunci dan menaikkan versinya tepat satu.
pub(super) async fn rename(
    conn: &mut PgConnection,
    client_id: Uuid,
    id: Uuid,
    expected_version: i32,
    by: Uuid,
    name: &str,
) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"UPDATE app.corporate_participant_group
           SET name = $5, version = version + 1, updated_at = now(), updated_by = $4
           WHERE id = $1 AND corporate_client_id = $2 AND deleted_at IS NULL AND version = $3
           RETURNING version"#,
        id,
        client_id,
        expected_version,
        by,
        name,
    )
    .fetch_optional(conn)
    .await
}

/// Hapus lunak grup yang sudah dikunci (ADR-003); mengembalikan waktu hapus (jam database).
pub(super) async fn soft_delete(
    conn: &mut PgConnection,
    client_id: Uuid,
    id: Uuid,
    by: Uuid,
    reason: &str,
) -> Result<Option<OffsetDateTime>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"UPDATE app.corporate_participant_group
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

/// Mengakhiri semua keanggotaan aktif grup `id` (hapus grup, US-1919 AC7, KEPUTUSAN-1426); jumlah yang berakhir.
pub(super) async fn end_memberships_of_group(
    conn: &mut PgConnection,
    client_id: Uuid,
    id: Uuid,
    by: Uuid,
) -> Result<u64, sqlx::Error> {
    let r = sqlx::query!(
        r#"UPDATE app.corporate_participant_group_member
           SET deleted_at = now(), deleted_by = $3, delete_reason = 'group_deleted', updated_at = now(),
               updated_by = $3
           WHERE corporate_client_id = $1 AND corporate_participant_group_id = $2 AND deleted_at IS NULL"#,
        client_id,
        id,
        by,
    )
    .execute(conn)
    .await?;
    Ok(r.rows_affected())
}

/// Memasukkan peserta `participant_ids` (sudah dikunci, milik `client_id`) ke grup `group_id`; peserta yang sudah
/// menjadi anggota aktif dilewati (US-1919 AC5). Mengembalikan jumlah keanggotaan baru.
pub(super) async fn add_members(
    conn: &mut PgConnection,
    client_id: Uuid,
    group_id: Uuid,
    participant_ids: &[Uuid],
    by: Uuid,
) -> Result<u64, sqlx::Error> {
    let ids: Vec<Uuid> = participant_ids
        .iter()
        .map(|_| foundation::new_id())
        .collect();
    let r = sqlx::query!(
        r#"INSERT INTO app.corporate_participant_group_member
             (id, created_by, updated_by, corporate_client_id, corporate_participant_group_id, corporate_participant_id)
           SELECT u.id, $1, $1, $2, $3, u.participant_id
           FROM unnest($4::uuid[], $5::uuid[]) AS u(id, participant_id)
           ON CONFLICT (corporate_participant_group_id, corporate_participant_id) WHERE deleted_at IS NULL
           DO NOTHING"#,
        by,
        client_id,
        group_id,
        &ids,
        participant_ids,
    )
    .execute(conn)
    .await?;
    Ok(r.rows_affected())
}

/// Mengakhiri keanggotaan aktif peserta `participant_ids` di grup `group_id` (US-1919 AC6); peserta yang bukan anggota
/// dilewati. Mengembalikan jumlah keanggotaan yang berakhir.
pub(super) async fn remove_members(
    conn: &mut PgConnection,
    client_id: Uuid,
    group_id: Uuid,
    participant_ids: &[Uuid],
    by: Uuid,
) -> Result<u64, sqlx::Error> {
    let r = sqlx::query!(
        r#"UPDATE app.corporate_participant_group_member
           SET deleted_at = now(), deleted_by = $4, delete_reason = 'removed_from_group', updated_at = now(),
               updated_by = $4
           WHERE corporate_client_id = $1 AND corporate_participant_group_id = $2
             AND corporate_participant_id = ANY($3) AND deleted_at IS NULL"#,
        client_id,
        group_id,
        participant_ids,
        by,
    )
    .execute(conn)
    .await?;
    Ok(r.rows_affected())
}

/// Jumlah anggota aktif grup `group_id` (peserta belum dihapus).
pub(super) async fn member_count(
    conn: &mut PgConnection,
    client_id: Uuid,
    group_id: Uuid,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.corporate_participant_group_member m
             JOIN app.corporate_participant p
               ON p.id = m.corporate_participant_id AND p.corporate_client_id = m.corporate_client_id
                  AND p.deleted_at IS NULL
           WHERE m.corporate_client_id = $1 AND m.corporate_participant_group_id = $2 AND m.deleted_at IS NULL"#,
        client_id,
        group_id,
    )
    .fetch_one(conn)
    .await
}
