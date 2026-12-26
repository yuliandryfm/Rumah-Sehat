//! Query sqlx atas tabel milik modul `platform`: `upload_slot` (A19.5, kelas O) dan `stored_file`
//! (A19.6, kelas M). Hak `rs_app`: upload_slot S/I/U/D; stored_file S/I/U tanpa DELETE (ADR-003).
//!
//! Siklus slot (TD-17): dibuat → (divalidasi: `sanitized_object_key` diklaim) → dipakai atau ditolak
//! (`consumed_at`, tombstone) → dihapus pembersih setelah `expires_at` + jeda, bersama semua versi objek
//! mentahnya. Selama tombstone, URL unggah lama yang masih berlaku tidak dapat lagi menghasilkan berkas.

use super::domain::SlotOwner;
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Baris `upload_slot`.
pub(super) struct SlotRow {
    pub(super) id: Uuid,
    pub(super) expires_at: OffsetDateTime,
    pub(super) owner_account_id: Option<Uuid>,
    pub(super) owner_partner_id: Option<Uuid>,
    pub(super) bucket: String,
    pub(super) object_key: String,
    pub(super) allowed_mime_type: String,
    pub(super) max_size_bytes: i32,
    pub(super) consumed_at: Option<OffsetDateTime>,
    pub(super) sanitized_object_key: Option<String>,
}

/// Slot baru.
pub(super) struct NewSlot<'a> {
    pub(super) id: Uuid,
    /// Waktu pembuatan menurut jam aplikasi (sumber waktu yang sama dengan hitungan kuota).
    pub(super) created_at: OffsetDateTime,
    pub(super) expires_at: OffsetDateTime,
    /// Akun atau rekanan pemilik (DD A19.5, `ck_upload_slot_owner`).
    pub(super) owner: SlotOwner,
    pub(super) bucket: &'a str,
    pub(super) object_key: &'a str,
    pub(super) allowed_mime_type: &'a str,
    pub(super) max_size_bytes: i32,
}

pub(super) async fn insert_slot(pool: &PgPool, slot: &NewSlot<'_>) -> Result<(), sqlx::Error> {
    let (owner_account_id, owner_partner_id) = slot.owner.columns();
    sqlx::query!(
        "INSERT INTO app.upload_slot \
           (id, created_at, expires_at, owner_account_id, owner_partner_id, bucket, object_key, allowed_mime_type, \
            max_size_bytes) \
         VALUES ($1, $8, $2, $3, $9, $4, $5, $6, $7)",
        slot.id,
        slot.expires_at,
        owner_account_id,
        slot.bucket,
        slot.object_key,
        slot.allowed_mime_type,
        slot.max_size_bytes,
        slot.created_at,
        owner_partner_id,
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub(super) async fn find_slot(pool: &PgPool, id: Uuid) -> Result<Option<SlotRow>, sqlx::Error> {
    sqlx::query_as!(
        SlotRow,
        "SELECT id, expires_at, owner_account_id, owner_partner_id, bucket, object_key, allowed_mime_type, \
                max_size_bytes, consumed_at, sanitized_object_key \
         FROM app.upload_slot WHERE id = $1",
        id,
    )
    .fetch_optional(pool)
    .await
}

/// Mengklaim slot untuk satu hasil kode ulang sebelum objeknya ditulis, supaya objek di prefiks `files/`
/// selalu tercatat (rekonsiliasi) dan validasi bersamaan atas slot yang sama hanya satu yang menang.
/// Hanya berhasil bila slot milik `owner`, belum dipakai, belum diklaim, dan belum kedaluwarsa pada `now`.
pub(super) async fn claim_slot(
    pool: &PgPool,
    id: Uuid,
    owner: SlotOwner,
    sanitized_object_key: &str,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let (owner_account_id, owner_partner_id) = owner.columns();
    let r = sqlx::query!(
        "UPDATE app.upload_slot SET sanitized_object_key = $3 \
         WHERE id = $1 AND owner_account_id IS NOT DISTINCT FROM $2 \
           AND owner_partner_id IS NOT DISTINCT FROM $5 AND consumed_at IS NULL \
           AND sanitized_object_key IS NULL AND expires_at > $4",
        id,
        owner_account_id,
        sanitized_object_key,
        now,
        owner_partner_id,
    )
    .execute(pool)
    .await?;
    Ok(r.rows_affected() == 1)
}

/// Melepas klaim setelah objek hasil kode ulang gagal ditulis atau dibuang, sehingga validasi dapat
/// diulang selama berkas mentahnya masih ada.
pub(super) async fn release_claim(
    pool: &PgPool,
    id: Uuid,
    sanitized_object_key: &str,
) -> Result<bool, sqlx::Error> {
    let r = sqlx::query!(
        "UPDATE app.upload_slot SET sanitized_object_key = NULL \
         WHERE id = $1 AND sanitized_object_key = $2 AND consumed_at IS NULL",
        id,
        sanitized_object_key,
    )
    .execute(pool)
    .await?;
    Ok(r.rows_affected() == 1)
}

/// `true` bila objek hasil validasi `sanitized_object_key` sudah tercatat di `stored_file` (transaksi pemanggil
/// ternyata ter-commit, misalnya galat saat commit yang sebenarnya berhasil).
pub(super) async fn sanitized_recorded(
    pool: &PgPool,
    sanitized_object_key: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.stored_file WHERE object_key = $1) AS "recorded!""#,
        sanitized_object_key,
    )
    .fetch_one(pool)
    .await
}

/// `true` bila slot `id` milik `owner` masih terbuka: belum dipakai atau ditolak dan belum kedaluwarsa pada `now`
/// (mungkin sedang diklaim validasi lain, atau klaimnya baru dilepas).
pub(super) async fn slot_open(
    pool: &PgPool,
    id: Uuid,
    owner: SlotOwner,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let (owner_account_id, owner_partner_id) = owner.columns();
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM app.upload_slot
              WHERE id = $1 AND owner_account_id IS NOT DISTINCT FROM $2
                AND owner_partner_id IS NOT DISTINCT FROM $3 AND consumed_at IS NULL
                AND expires_at > $4) AS "open!""#,
        id,
        owner_account_id,
        owner_partner_id,
        now,
    )
    .fetch_one(pool)
    .await
}

/// Menutup slot yang berkasnya ditolak (tombstone): tidak dapat divalidasi atau dipakai lagi; baris tetap
/// ada sampai pembersih menghapusnya.
pub(super) async fn close_slot(
    pool: &PgPool,
    id: Uuid,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let r = sqlx::query!(
        "UPDATE app.upload_slot SET consumed_at = $2 WHERE id = $1 AND consumed_at IS NULL",
        id,
        now,
    )
    .execute(pool)
    .await?;
    Ok(r.rows_affected() == 1)
}

/// Memakai slot sekali di transaksi pemanggil (tombstone, bukan DELETE): hanya bila masih milik `owner`,
/// belum dipakai, klaimnya untuk `sanitized_object_key` ini, dan belum kedaluwarsa pada `now`. Syarat
/// kedaluwarsa menjamin pembersih (yang hanya menyentuh slot lewat `expires_at` + jeda) tidak pernah
/// menghapus berkas yang baru dicatat.
pub(super) async fn consume_slot(
    conn: &mut PgConnection,
    id: Uuid,
    owner: SlotOwner,
    sanitized_object_key: &str,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let (owner_account_id, owner_partner_id) = owner.columns();
    let r = sqlx::query!(
        "UPDATE app.upload_slot SET consumed_at = $4 \
         WHERE id = $1 AND owner_account_id IS NOT DISTINCT FROM $2 \
           AND owner_partner_id IS NOT DISTINCT FROM $5 AND consumed_at IS NULL \
           AND sanitized_object_key = $3 AND expires_at > $4",
        id,
        owner_account_id,
        sanitized_object_key,
        now,
        owner_partner_id,
    )
    .execute(&mut *conn)
    .await?;
    Ok(r.rows_affected() == 1)
}

/// Slot yang lewat batas pembersihan, beserta apakah hasil kode ulangnya sudah dicatat di `stored_file`.
pub(super) struct ExpiredSlotRow {
    pub(super) id: Uuid,
    pub(super) bucket: String,
    pub(super) object_key: String,
    pub(super) sanitized_object_key: Option<String>,
    pub(super) recorded: bool,
}

/// Slot yang objeknya dan barisnya boleh dibersihkan: `expires_at` sebelum `cutoff` **dan** `created_at` sebelum
/// `quota_cutoff`. Baris slot adalah dasar hitungan kuota unggah per akun (jendela terpanjang
/// `UPLOAD_SLOT_QUOTA_RETENTION`), jadi tidak dihapus lebih awal dari itu walau sudah kedaluwarsa (review T1
/// F1-T102); objeknya ikut menunggu, karena baris yang tersisa tanpa penanda "objek sudah dibersihkan" akan
/// diproses ulang tiap putaran.
pub(super) async fn expired_slots(
    pool: &PgPool,
    cutoff: OffsetDateTime,
    quota_cutoff: OffsetDateTime,
    limit: i64,
) -> Result<Vec<ExpiredSlotRow>, sqlx::Error> {
    sqlx::query_as!(
        ExpiredSlotRow,
        r#"SELECT s.id, s.bucket, s.object_key, s.sanitized_object_key,
                  EXISTS (SELECT 1 FROM app.stored_file f WHERE f.object_key = s.sanitized_object_key)
                    AS "recorded!"
           FROM app.upload_slot s
           WHERE s.expires_at < $1 AND s.created_at < $3
           ORDER BY s.expires_at
           LIMIT $2"#,
        cutoff,
        limit,
        quota_cutoff,
    )
    .fetch_all(pool)
    .await
}

/// Menghapus baris slot yang sudah lewat batas pembersihan (setelah objeknya dihapus).
pub(super) async fn delete_expired_slot(
    pool: &PgPool,
    id: Uuid,
    cutoff: OffsetDateTime,
    quota_cutoff: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let r = sqlx::query!(
        "DELETE FROM app.upload_slot WHERE id = $1 AND expires_at < $2 AND created_at < $3",
        id,
        cutoff,
        quota_cutoff,
    )
    .execute(pool)
    .await?;
    Ok(r.rows_affected() == 1)
}

/// Kunci objek mentah (`incoming/`) yang masih punya slot.
pub(super) async fn known_incoming_keys(
    pool: &PgPool,
    keys: &[String],
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT object_key FROM app.upload_slot WHERE object_key = ANY($1)",
        keys,
    )
    .fetch_all(pool)
    .await
}

/// Kunci objek berkas (`files/`) yang tercatat di `stored_file` atau masih diklaim slot.
pub(super) async fn known_file_keys(
    pool: &PgPool,
    keys: &[String],
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT object_key AS "object_key!" FROM app.stored_file WHERE object_key = ANY($1)
           UNION
           SELECT sanitized_object_key AS "object_key!" FROM app.upload_slot
           WHERE sanitized_object_key = ANY($1)"#,
        keys,
    )
    .fetch_all(pool)
    .await
}

/// Baris `stored_file` yang objeknya seharusnya ada (belum dimusnahkan), untuk rekonsiliasi arah
/// database → bucket.
pub(super) struct LiveFileRow {
    pub(super) id: Uuid,
    pub(super) object_key: String,
}

pub(super) async fn live_files_page(
    pool: &PgPool,
    bucket: &str,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<LiveFileRow>, sqlx::Error> {
    sqlx::query_as!(
        LiveFileRow,
        "SELECT id, object_key FROM app.stored_file \
         WHERE bucket = $1 AND purged_at IS NULL AND ($2::uuid IS NULL OR id > $2) \
         ORDER BY id LIMIT $3",
        bucket,
        after,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Berkas yang dapat diunduh (belum dihapus lunak dan belum dimusnahkan, ADR-003, ADR-018 butir 5).
pub(super) struct FileForDownload {
    pub(super) id: Uuid,
    pub(super) bucket: String,
    pub(super) object_key: String,
    pub(super) category: String,
    pub(super) owner_account_id: Option<Uuid>,
    pub(super) mime_type: String,
    pub(super) size_bytes: i32,
}

pub(super) async fn find_file_for_download(
    pool: &PgPool,
    id: Uuid,
) -> Result<Option<FileForDownload>, sqlx::Error> {
    sqlx::query_as!(
        FileForDownload,
        "SELECT id, bucket, object_key, category, owner_account_id, mime_type, size_bytes \
         FROM app.stored_file WHERE id = $1 AND deleted_at IS NULL AND purged_at IS NULL",
        id,
    )
    .fetch_optional(pool)
    .await
}

/// Berkas tervalidasi di bucket tanpa data pribadi (`public_content` atau `public_catalog`), tidak terhapus, belum
/// dimusnahkan.
pub(super) struct PublicFileRow {
    pub(super) object_key: String,
    pub(super) mime_type: String,
    pub(super) size_bytes: i32,
}

pub(super) async fn find_public_file(
    pool: &PgPool,
    bucket: &str,
    id: Uuid,
) -> Result<Option<PublicFileRow>, sqlx::Error> {
    sqlx::query_as!(
        PublicFileRow,
        "SELECT object_key, mime_type, size_bytes FROM app.stored_file \
         WHERE id = $1 AND bucket = $2 AND deleted_at IS NULL AND purged_at IS NULL",
        id,
        bucket,
    )
    .fetch_optional(pool)
    .await
}

/// Baris `stored_file` baru (lolos validasi).
pub(super) struct NewStoredFile<'a> {
    pub(super) id: Uuid,
    /// Akun pelaku (`created_by`); `None` = dicatat sistem rekanan atau sistem.
    pub(super) actor_account_id: Option<Uuid>,
    pub(super) bucket: &'a str,
    pub(super) object_key: &'a str,
    pub(super) category: &'a str,
    pub(super) owner_account_id: Option<Uuid>,
    pub(super) container_type: Option<&'a str>,
    pub(super) container_id: Option<Uuid>,
    pub(super) mime_type: &'a str,
    pub(super) size_bytes: i32,
    pub(super) sha256: &'a [u8],
    pub(super) validated_at: OffsetDateTime,
}

pub(super) async fn insert_stored_file(
    conn: &mut PgConnection,
    f: &NewStoredFile<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.stored_file \
           (id, created_by, updated_by, bucket, object_key, category, owner_account_id, \
            container_type, container_id, mime_type, size_bytes, sha256, validated_at) \
         VALUES ($1, $2, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        f.id,
        f.actor_account_id,
        f.bucket,
        f.object_key,
        f.category,
        f.owner_account_id,
        f.container_type,
        f.container_id,
        f.mime_type,
        f.size_bytes,
        f.sha256,
        f.validated_at,
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Kode alasan aktif satu konteks (A6.7 `reason_code`), urut ID (F1-T62).
pub(super) async fn active_reason_codes(
    conn: &mut PgConnection,
    context: &str,
) -> Result<Vec<super::api::ReasonCode>, sqlx::Error> {
    sqlx::query_as!(
        super::api::ReasonCode,
        "SELECT code, label FROM app.reason_code \
         WHERE context = $1 AND deleted_at IS NULL ORDER BY id",
        context,
    )
    .fetch_all(conn)
    .await
}

/// Menghapus lunak satu berkas (ADR-003): `deleted_at`, `deleted_by`, `delete_reason`. Objeknya tetap di bucket
/// sampai pemusnahan retensi (ADR-018 butir 5). `false` bila tidak ada berkas aktif dengan ID itu.
pub(super) async fn soft_delete_file(
    conn: &mut PgConnection,
    id: Uuid,
    by: Uuid,
    reason: &str,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let r = sqlx::query!(
        "UPDATE app.stored_file \
         SET deleted_at = $4, deleted_by = $2, delete_reason = $3, updated_at = $4, updated_by = $2 \
         WHERE id = $1 AND deleted_at IS NULL",
        id,
        by,
        reason,
        now,
    )
    .execute(conn)
    .await?;
    Ok(r.rows_affected() == 1)
}

/// Jumlah slot yang dibuat `owner` di `bucket` sejak `since` (kuota unggah per akun, F1-T102). Pembersih tidak
/// menghapus baris slot sebelum `created_at` + `UPLOAD_SLOT_QUOTA_RETENTION`, jadi jendela sampai satu jam
/// terbaca penuh. `created_at` diisi jam aplikasi (sama dengan `since`). Index
/// `ix_upload_slot_owner_account_id_bucket_created_at` melayani query ini.
pub(super) async fn count_slots_since(
    pool: &PgPool,
    owner: Uuid,
    bucket: &str,
    since: OffsetDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.upload_slot
           WHERE owner_account_id = $1 AND bucket = $2 AND created_at > $3"#,
        owner,
        bucket,
        since,
    )
    .fetch_one(pool)
    .await
}
