//! SQL peserta pesanan korporat (CR-051 P4, US-1906 AC1b-AC2): himpunan peserta dari pilihan grup atau semua peserta
//! (`corporate_participant`, `corporate_participant_group`, `corporate_participant_group_member`, dibaca saja), dan
//! snapshot saat konfirmasi (`corporate_order_participant` MS, `corporate_order_group_snapshot` T, migrasi
//! `20261208100000`; hanya `INSERT`, ADR-004, KEPUTUSAN-69). Semua pembacaan dan penulisan memfilter
//! `corporate_client_id` perusahaan sesi (ADR-028 butir 1); [`group_owners`] hanya untuk `authz::corporate_object`. Peserta
//! terhapus lunak atau teranonimkan dan keanggotaan atau grup terhapus tidak pernah ikut (KU-04). TD-1360: saringan dan
//! ringkasan jumlah status undangan HR membaca `corporate_invitation` dan `corporate_invitation_state` (dibaca saja,
//! dengan filter perusahaan yang sama).

use super::selection::Member;
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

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
    /// Baris sudah dihapus atau dianonimkan (`deleted_at` atau `anonymized_at` terisi; KEPUTUSAN-3106).
    pub(super) removed: bool,
}

/// Urutan daftar snapshot peserta pesanan (TD-2122).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SnapshotOrder {
    /// Daftar HR (rekap kehadiran, tab Peserta, ringkasan hasil, dan ekspornya): peserta terdaftar urut nama lalu ID
    /// peserta, lalu peserta yang tidak lagi terdaftar (baris dihapus atau dianonimkan) urut ID peserta saja, supaya
    /// posisi baris "Peserta tidak lagi terdaftar" tidak membocorkan huruf awal namanya (KEPUTUSAN-3106).
    Hr,
    /// Daftar Back Office: urut nama lalu ID peserta untuk semua baris (KEPUTUSAN-3202).
    Backoffice,
}

impl SnapshotOrder {
    /// Baris yang tidak lagi terdaftar diurutkan di belakang tanpa kunci nama.
    pub(super) const fn removed_last(self) -> bool {
        matches!(self, Self::Hr)
    }
}

/// Posisi kursor daftar snapshot peserta pesanan: kunci urut `(tidak lagi terdaftar, kunci nama, ID peserta)`. Untuk
/// [`SnapshotOrder::Hr`] baris yang tidak lagi terdaftar berkunci `(true, '', ID)`; selain itu `(false, lower(nama), ID)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SnapshotCursor {
    pub(super) removed: bool,
    pub(super) name_key: String,
    pub(super) participant_id: Uuid,
}

impl SnapshotCursor {
    /// Parameter SQL kursor: `(removed, name_key, participant_id)`, semuanya `None` tanpa kursor.
    pub(super) fn binds(after: Option<&Self>) -> (Option<bool>, Option<&str>, Option<Uuid>) {
        after.map_or((None, None, None), |c| {
            (
                Some(c.removed),
                Some(c.name_key.as_str()),
                Some(c.participant_id),
            )
        })
    }
}

/// Kursor baris snapshot peserta `participant_id` di pesanan `order_id` milik `client_id` menurut urutan `order`;
/// `None` = peserta di luar snapshot pesanan.
pub(super) async fn snapshot_cursor(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
    order: SnapshotOrder,
) -> Result<Option<SnapshotCursor>, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT g.gone AS "removed!", CASE WHEN g.gone THEN '' ELSE lower(p.full_name) END AS "name_key!"
           FROM app.corporate_order_participant p
           CROSS JOIN LATERAL (
             SELECT ($4::bool AND (p.deleted_at IS NOT NULL OR p.anonymized_at IS NOT NULL)) AS gone
           ) g
           WHERE p.corporate_order_id = $1 AND p.corporate_client_id = $2 AND p.corporate_participant_id = $3"#,
        order_id,
        client_id,
        participant_id,
        order.removed_last(),
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| SnapshotCursor {
        removed: r.removed,
        name_key: r.name_key,
        participant_id,
    }))
}

/// Satu halaman snapshot peserta pesanan `order_id` milik `client_id` untuk HR ([`SnapshotOrder::Hr`]) sesudah kursor.
pub(super) async fn snapshot_page(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
    after: Option<&SnapshotCursor>,
    limit: i64,
) -> Result<Vec<SnapshotRow>, sqlx::Error> {
    let (after_removed, after_key, after_id) = SnapshotCursor::binds(after);
    sqlx::query_as!(
        SnapshotRow,
        r#"SELECT p.corporate_participant_id, p.full_name, p.email, p.phone, p.employee_number,
                  (p.deleted_at IS NOT NULL OR p.anonymized_at IS NOT NULL) AS "removed!"
           FROM app.corporate_order_participant p
           CROSS JOIN LATERAL (SELECT (p.deleted_at IS NOT NULL OR p.anonymized_at IS NOT NULL) AS gone) g
           WHERE p.corporate_order_id = $1 AND p.corporate_client_id = $2
             AND ($3::bool IS NULL OR $4::text IS NULL OR $5::uuid IS NULL
                  OR (g.gone, CASE WHEN g.gone THEN '' ELSE lower(p.full_name) END, p.corporate_participant_id)
                     > ($3, $4, $5))
           ORDER BY g.gone, CASE WHEN g.gone THEN '' ELSE lower(p.full_name) END, p.corporate_participant_id
           LIMIT $6"#,
        order_id,
        client_id,
        after_removed,
        after_key,
        after_id,
        limit,
    )
    .fetch_all(pool)
    .await
}

// ------------------------------------------------------------------ status undangan HR di SQL (TD-1360)
//
// Saringan dan ringkasan jumlah tab Peserta menurunkan status undangan HR di SQL supaya berlaku untuk seluruh pesanan,
// bukan per halaman. Rumusnya WAJIB sama dengan `HrInvitationStatus::derive` (undangan terbaru per peserta menurut
// `created_at DESC, id DESC`, sama dengan `invitation::repo::latest_for_participants`; tanpa undangan: `no_email` bila
// snapshot tanpa email, selain itu `not_sent`; `queued`/`sent` dengan `expires_at <= now` = `expired`; selain itu status
// tersimpan). Kesamaan diuji di `tests/corporate_order_participant_status.rs` (setiap status: saringan = status butir =
// ringkasan). Kedua query di bawah memuat CTE yang sama persis; ubah keduanya bersamaan.

/// Satu halaman snapshot peserta pesanan `order_id` milik `client_id` yang status undangan HR-nya (pada `now`) termasuk
/// `statuses`, urutan [`SnapshotOrder::Hr`] sesudah kursor (TD-2122).
pub(super) async fn snapshot_page_by_invitation_status(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
    now: OffsetDateTime,
    statuses: &[String],
    after: Option<&SnapshotCursor>,
    limit: i64,
) -> Result<Vec<SnapshotRow>, sqlx::Error> {
    let (after_removed, after_key, after_id) = SnapshotCursor::binds(after);
    sqlx::query_as!(
        SnapshotRow,
        r#"WITH latest AS (
               SELECT DISTINCT ON (i.corporate_participant_id)
                      i.corporate_participant_id, s.status, i.expires_at
               FROM app.corporate_invitation i
               JOIN app.corporate_invitation_state s
                 ON s.corporate_invitation_id = i.id AND s.corporate_client_id = i.corporate_client_id
               WHERE i.corporate_order_id = $1 AND i.corporate_client_id = $2
               ORDER BY i.corporate_participant_id, i.created_at DESC, i.id DESC
           ), derived AS (
               SELECT p.corporate_participant_id, p.full_name, p.email, p.phone, p.employee_number,
                      (p.deleted_at IS NOT NULL OR p.anonymized_at IS NOT NULL) AS removed,
                      CASE
                        WHEN l.status IS NULL THEN CASE WHEN p.email IS NULL THEN 'no_email' ELSE 'not_sent' END
                        WHEN l.status IN ('queued', 'sent') AND l.expires_at <= $3 THEN 'expired'
                        ELSE l.status
                      END AS hr_status
               FROM app.corporate_order_participant p
               LEFT JOIN latest l ON l.corporate_participant_id = p.corporate_participant_id
               WHERE p.corporate_order_id = $1 AND p.corporate_client_id = $2
           )
           SELECT corporate_participant_id AS "corporate_participant_id!", full_name AS "full_name!",
                  email, phone, employee_number, removed AS "removed!"
           FROM derived
           WHERE hr_status = ANY($4)
             AND ($5::bool IS NULL OR $6::text IS NULL OR $7::uuid IS NULL
                  OR (removed, CASE WHEN removed THEN '' ELSE lower(full_name) END, corporate_participant_id)
                     > ($5, $6, $7))
           ORDER BY removed, CASE WHEN removed THEN '' ELSE lower(full_name) END, corporate_participant_id
           LIMIT $8"#,
        order_id,
        client_id,
        now,
        statuses,
        after_removed,
        after_key,
        after_id,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Jumlah snapshot peserta pesanan `order_id` milik `client_id` per status undangan HR pada `now`: `(kode status, n)`.
/// Status tanpa peserta tidak muncul.
pub(super) async fn invitation_status_counts(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
    now: OffsetDateTime,
) -> Result<Vec<(String, i64)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"WITH latest AS (
               SELECT DISTINCT ON (i.corporate_participant_id)
                      i.corporate_participant_id, s.status, i.expires_at
               FROM app.corporate_invitation i
               JOIN app.corporate_invitation_state s
                 ON s.corporate_invitation_id = i.id AND s.corporate_client_id = i.corporate_client_id
               WHERE i.corporate_order_id = $1 AND i.corporate_client_id = $2
               ORDER BY i.corporate_participant_id, i.created_at DESC, i.id DESC
           ), derived AS (
               SELECT CASE
                        WHEN l.status IS NULL THEN CASE WHEN p.email IS NULL THEN 'no_email' ELSE 'not_sent' END
                        WHEN l.status IN ('queued', 'sent') AND l.expires_at <= $3 THEN 'expired'
                        ELSE l.status
                      END AS hr_status
               FROM app.corporate_order_participant p
               LEFT JOIN latest l ON l.corporate_participant_id = p.corporate_participant_id
               WHERE p.corporate_order_id = $1 AND p.corporate_client_id = $2
           )
           SELECT hr_status AS "hr_status!", count(*) AS "n!"
           FROM derived
           GROUP BY hr_status"#,
        order_id,
        client_id,
        now,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.hr_status, r.n)).collect())
}
