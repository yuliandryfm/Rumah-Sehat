//! SQL peserta pesanan korporat (CR-051 P4, US-1906 AC1b-AC2): himpunan peserta dari pilihan grup atau semua peserta
//! (`corporate_participant`, `corporate_participant_group`, `corporate_participant_group_member`, dibaca saja), dan
//! snapshot saat konfirmasi (`corporate_order_participant` MS, `corporate_order_group_snapshot` T, migrasi
//! `20261208100000`; hanya `INSERT`, ADR-004, KEPUTUSAN-69). Semua pembacaan dan penulisan memfilter
//! `corporate_client_id` perusahaan sesi (ADR-028 butir 1); [`group_owners`] hanya untuk `authz::corporate_object`. Peserta
//! terhapus lunak atau teranonimkan dan keanggotaan atau grup terhapus tidak pernah ikut (KU-04).

use super::selection::Member;
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};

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

/// Grup aktif terpilih beserta jumlah anggota aktifnya (peserta belum dihapus).
pub(super) struct SelectedGroup {
    pub(super) id: Uuid,
    pub(super) name: String,
    pub(super) member_count: i64,
}

/// Grup aktif milik `client_id` di antara `ids`, urut nama. Grup terhapus atau milik perusahaan lain tidak muncul.
pub(super) async fn active_groups(
    conn: &mut PgConnection,
    client_id: Uuid,
    ids: &[Uuid],
) -> Result<Vec<SelectedGroup>, sqlx::Error> {
    sqlx::query_as!(
        SelectedGroup,
        r#"SELECT g.id, g.name,
                  (SELECT count(*) FROM app.corporate_participant_group_member m
                     JOIN app.corporate_participant p
                       ON p.id = m.corporate_participant_id AND p.corporate_client_id = m.corporate_client_id
                          AND p.deleted_at IS NULL AND p.anonymized_at IS NULL
                    WHERE m.corporate_participant_group_id = g.id AND m.corporate_client_id = g.corporate_client_id
                      AND m.deleted_at IS NULL) AS "member_count!"
           FROM app.corporate_participant_group g
           WHERE g.corporate_client_id = $1 AND g.id = ANY($2) AND g.deleted_at IS NULL
           ORDER BY lower(g.name), g.id"#,
        client_id,
        ids,
    )
    .fetch_all(conn)
    .await
}

/// Himpunan peserta pilihan (`all` = semua peserta aktif perusahaan; selain itu gabungan anggota aktif grup aktif
/// `group_ids`), satu baris per orang, urut ID.
pub(super) async fn members(
    conn: &mut PgConnection,
    client_id: Uuid,
    all: bool,
    group_ids: &[Uuid],
) -> Result<Vec<Member>, sqlx::Error> {
    sqlx::query_as!(
        Member,
        r#"SELECT p.id, p.version
           FROM app.corporate_participant p
           WHERE p.corporate_client_id = $1 AND p.deleted_at IS NULL AND p.anonymized_at IS NULL
             AND ($2::boolean OR EXISTS (
                   SELECT 1 FROM app.corporate_participant_group_member m
                     JOIN app.corporate_participant_group g
                       ON g.id = m.corporate_participant_group_id AND g.corporate_client_id = m.corporate_client_id
                          AND g.deleted_at IS NULL
                    WHERE m.corporate_participant_id = p.id AND m.corporate_client_id = p.corporate_client_id
                      AND m.deleted_at IS NULL AND m.corporate_participant_group_id = ANY($3)))
           ORDER BY p.id"#,
        client_id,
        all,
        group_ids,
    )
    .fetch_all(conn)
    .await
}

/// Satu baris pratinjau: peserta dan nama grup asalnya (grup terpilih yang memuatnya; untuk "Semua peserta" semua grup
/// aktifnya), urut nama grup.
pub(super) struct PreviewRow {
    pub(super) id: Uuid,
    pub(super) full_name: String,
    pub(super) email: Option<String>,
    pub(super) phone: Option<String>,
    pub(super) group_names: Vec<String>,
}

/// Kunci urut `lower(full_name)` peserta kursor `id` milik `client_id` (termasuk terhapus, supaya halaman berikutnya
/// tetap dapat dibaca); `None` bila bukan miliknya.
pub(super) async fn participant_sort_key(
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

/// Satu halaman pratinjau himpunan peserta (filter sama dengan [`members`]), urut nama lalu ID sesudah kursor.
pub(super) async fn preview_page(
    pool: &PgPool,
    client_id: Uuid,
    all: bool,
    group_ids: &[Uuid],
    after: Option<(String, Uuid)>,
    limit: i64,
) -> Result<Vec<PreviewRow>, sqlx::Error> {
    let (after_key, after_id) = match &after {
        Some((k, i)) => (Some(k.as_str()), Some(*i)),
        None => (None, None),
    };
    sqlx::query_as!(
        PreviewRow,
        r#"SELECT p.id, p.full_name, p.email, p.phone,
                  ARRAY(SELECT g.name FROM app.corporate_participant_group_member m
                          JOIN app.corporate_participant_group g
                            ON g.id = m.corporate_participant_group_id
                               AND g.corporate_client_id = m.corporate_client_id AND g.deleted_at IS NULL
                         WHERE m.corporate_participant_id = p.id AND m.corporate_client_id = p.corporate_client_id
                           AND m.deleted_at IS NULL AND ($2::boolean OR g.id = ANY($3))
                         ORDER BY lower(g.name), g.id) AS "group_names!"
           FROM app.corporate_participant p
           WHERE p.corporate_client_id = $1 AND p.deleted_at IS NULL AND p.anonymized_at IS NULL
             AND ($2::boolean OR EXISTS (
                   SELECT 1 FROM app.corporate_participant_group_member m
                     JOIN app.corporate_participant_group g
                       ON g.id = m.corporate_participant_group_id AND g.corporate_client_id = m.corporate_client_id
                          AND g.deleted_at IS NULL
                    WHERE m.corporate_participant_id = p.id AND m.corporate_client_id = p.corporate_client_id
                      AND m.deleted_at IS NULL AND m.corporate_participant_group_id = ANY($3)))
             AND ($4::text IS NULL OR $5::uuid IS NULL OR (lower(p.full_name), p.id) > ($4, $5))
           ORDER BY lower(p.full_name), p.id
           LIMIT $6"#,
        client_id,
        all,
        group_ids,
        after_key,
        after_id,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Menyalin peserta `members` (ID dan versi yang dilihat HR) ke snapshot pesanan `order_id` di transaksi konfirmasi.
/// Hanya peserta aktif milik `client_id` yang versinya masih sama yang tersalin; pemanggil membandingkan jumlah baris
/// dengan jumlah anggota (beda = daftar peserta berubah, transaksi batal).
pub(super) async fn insert_participant_snapshot(
    conn: &mut PgConnection,
    order_id: Uuid,
    client_id: Uuid,
    by: Uuid,
    members: &[Member],
) -> Result<u64, sqlx::Error> {
    let ids: Vec<Uuid> = members.iter().map(|m| m.id).collect();
    let versions: Vec<i32> = members.iter().map(|m| m.version).collect();
    let snapshot_ids: Vec<Uuid> = members.iter().map(|_| foundation::new_id()).collect();
    let r = sqlx::query!(
        r#"INSERT INTO app.corporate_order_participant
             (id, created_by, updated_by, corporate_order_id, corporate_client_id, corporate_participant_id, full_name,
              email, phone, birth_date, employee_number)
           SELECT s.snapshot_id, $4, $4, $1, $2, p.id, p.full_name, p.email, p.phone, p.birth_date, p.employee_number
           FROM unnest($3::uuid[], $5::uuid[], $6::integer[]) AS s(snapshot_id, participant_id, version)
           JOIN app.corporate_participant p
             ON p.id = s.participant_id AND p.version = s.version AND p.corporate_client_id = $2
                AND p.deleted_at IS NULL AND p.anonymized_at IS NULL"#,
        order_id,
        client_id,
        &snapshot_ids,
        by,
        &ids,
        &versions,
    )
    .execute(conn)
    .await?;
    Ok(r.rows_affected())
}

/// Menyalin grup terpilih (ID dan nama saat ini) ke snapshot grup pesanan `order_id`. Hanya grup aktif milik
/// `client_id`; pemanggil membandingkan jumlah baris dengan jumlah grup.
pub(super) async fn insert_group_snapshot(
    conn: &mut PgConnection,
    order_id: Uuid,
    client_id: Uuid,
    by: Uuid,
    group_ids: &[Uuid],
) -> Result<u64, sqlx::Error> {
    let snapshot_ids: Vec<Uuid> = group_ids.iter().map(|_| foundation::new_id()).collect();
    let r = sqlx::query!(
        r#"INSERT INTO app.corporate_order_group_snapshot
             (id, created_by, corporate_order_id, corporate_client_id, corporate_participant_group_id, group_name)
           SELECT s.snapshot_id, $4, $1, $2, g.id, g.name
           FROM unnest($3::uuid[], $5::uuid[]) AS s(snapshot_id, group_id)
           JOIN app.corporate_participant_group g
             ON g.id = s.group_id AND g.corporate_client_id = $2 AND g.deleted_at IS NULL"#,
        order_id,
        client_id,
        &snapshot_ids,
        by,
        group_ids,
    )
    .execute(conn)
    .await?;
    Ok(r.rows_affected())
}

/// Grup snapshot pesanan `order_id` milik `client_id`: `(ID grup, nama saat konfirmasi)`, urut nama.
pub(super) async fn order_groups(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Vec<(Uuid, String)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT corporate_participant_group_id, group_name FROM app.corporate_order_group_snapshot
           WHERE corporate_order_id = $1 AND corporate_client_id = $2
           ORDER BY lower(group_name), corporate_participant_group_id"#,
        order_id,
        client_id,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| (r.corporate_participant_group_id, r.group_name))
        .collect())
}

/// Jumlah baris snapshot peserta pesanan `order_id` milik `client_id` (0 = pesanan sebelum CR-051, KEPUTUSAN-1427).
pub(super) async fn order_participant_count(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.corporate_order_participant
           WHERE corporate_order_id = $1 AND corporate_client_id = $2"#,
        order_id,
        client_id,
    )
    .fetch_one(pool)
    .await
}

/// Satu baris snapshot peserta pesanan untuk HR.
pub(super) struct SnapshotRow {
    pub(super) corporate_participant_id: Uuid,
    pub(super) full_name: String,
    pub(super) email: Option<String>,
    pub(super) phone: Option<String>,
    pub(super) employee_number: Option<String>,
}

/// Kunci urut `lower(full_name)` baris snapshot peserta `participant_id` di pesanan `order_id` milik `client_id`.
pub(super) async fn snapshot_sort_key(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT lower(full_name) AS "k!" FROM app.corporate_order_participant
           WHERE corporate_order_id = $1 AND corporate_client_id = $2 AND corporate_participant_id = $3"#,
        order_id,
        client_id,
        participant_id,
    )
    .fetch_optional(pool)
    .await
}

/// Satu halaman snapshot peserta pesanan `order_id` milik `client_id`, urut nama lalu ID peserta sesudah kursor.
pub(super) async fn snapshot_page(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
    after: Option<(String, Uuid)>,
    limit: i64,
) -> Result<Vec<SnapshotRow>, sqlx::Error> {
    let (after_key, after_id) = match &after {
        Some((k, i)) => (Some(k.as_str()), Some(*i)),
        None => (None, None),
    };
    sqlx::query_as!(
        SnapshotRow,
        r#"SELECT corporate_participant_id, full_name, email, phone, employee_number
           FROM app.corporate_order_participant
           WHERE corporate_order_id = $1 AND corporate_client_id = $2
             AND ($3::text IS NULL OR $4::uuid IS NULL OR (lower(full_name), corporate_participant_id) > ($3, $4))
           ORDER BY lower(full_name), corporate_participant_id
           LIMIT $5"#,
        order_id,
        client_id,
        after_key,
        after_id,
        limit,
    )
    .fetch_all(pool)
    .await
}
