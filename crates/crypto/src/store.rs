//! Penyimpanan baris `data_key` (DD A19.7) di database aplikasi (F1-T60). Tabel ini milik crate `crypto`
//! (`apps/rs-backend/module-tables.toml`, coding-standards §1.3): modul bisnis menulis dan membaca baris
//! wadah DEK hanya lewat fungsi di sini, di transaksi use case pemanggil (KEPUTUSAN-114).
//!
//! Role aplikasi hanya punya `SELECT`, `INSERT` (tanpa `UPDATE`/`DELETE`; pemusnahan oleh pekerja privasi,
//! ADR-013 butir 5). Galat database dipetakan ke [`CryptoError::Store`] tanpa pesan atau DETAIL, karena
//! DETAIL pelanggaran constraint dapat memuat `wrapped_dek` (TD-03).
//!
//! Acuan retensi sekali-isi (`data_key_retention_anchor`, DD A19.10, KEPUTUSAN-155) juga hanya lewat sini: modul bisnis
//! menulis kategori dan acuan waktu saat nasib wadah diketahui (mis. pesanan konsultasi yang tidak pernah dibayar,
//! ADR-038 butir 5); trigger `single_source` menolak acuan kedua.

use crate::error::CryptoError;
use crate::keyring::{DataKeyRecord, NewDataKey};
use foundation::{Sensitive, Uuid};
use sqlx::PgConnection;

/// Menyisipkan baris wadah DEK baru ([`crate::Keyring::create_data_key`]) di transaksi pemanggil, sebelum
/// baris bisnis yang merujuknya (`*_data_key_id`).
pub async fn insert_data_key(conn: &mut PgConnection, row: &NewDataKey) -> Result<(), CryptoError> {
    sqlx::query!(
        "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref, \
                                   retention_category, retention_anchor_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        row.id,
        row.container_type.as_str(),
        row.container_id,
        row.wrapped_dek.expose().as_slice(),
        row.kek_ref,
        row.retention_category,
        row.retention_anchor_at,
    )
    .execute(conn)
    .await
    .map_err(|_| CryptoError::Store)?;
    Ok(())
}

struct Row {
    id: Uuid,
    container_type: String,
    container_id: Uuid,
    wrapped_dek: Option<Vec<u8>>,
    kek_ref: String,
    shredded_at: Option<time::OffsetDateTime>,
}

/// Membaca baris wadah DEK `data_key_id` untuk [`crate::Keyring::open_data_key`]. `None` bila tidak ada.
/// Wadah yang diharapkan tetap diperiksa keyring saat membuka (bukan di query).
pub async fn load_data_key(
    conn: &mut PgConnection,
    data_key_id: Uuid,
) -> Result<Option<DataKeyRecord>, CryptoError> {
    let row = sqlx::query_as!(
        Row,
        "SELECT id, container_type, container_id, wrapped_dek, kek_ref, shredded_at \
         FROM app.data_key WHERE id = $1",
        data_key_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(|_| CryptoError::Store)?;
    Ok(row.map(record_of))
}

/// Membaca sekaligus baris wadah DEK `data_key_ids` (satu query; TD-1523) untuk [`crate::Keyring::open_data_key`]. ID
/// yang tidak ada tidak muncul di hasil (pemanggil memeriksa); urutan hasil tidak dijamin. Sama dengan
/// [`load_data_key`]: wadah yang diharapkan tetap diperiksa keyring saat membuka.
pub async fn load_data_keys(
    conn: &mut PgConnection,
    data_key_ids: &[Uuid],
) -> Result<Vec<DataKeyRecord>, CryptoError> {
    if data_key_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query_as!(
        Row,
        "SELECT id, container_type, container_id, wrapped_dek, kek_ref, shredded_at \
         FROM app.data_key WHERE id = ANY($1)",
        data_key_ids,
    )
    .fetch_all(conn)
    .await
    .map_err(|_| CryptoError::Store)?;
    Ok(rows.into_iter().map(record_of).collect())
}

fn record_of(r: Row) -> DataKeyRecord {
    DataKeyRecord {
        id: r.id,
        container_type: r.container_type,
        container_id: r.container_id,
        wrapped_dek: r.wrapped_dek.map(Sensitive::new),
        kek_ref: r.kek_ref,
        shredded_at: r.shredded_at,
    }
}

/// Menulis acuan retensi sekali-isi untuk DEK `data_key_id` (DD A19.10) di transaksi pemanggil. Acuan kedua, atau
/// kategori yang berbeda dari `data_key.retention_category` yang sudah terisi, ditolak trigger database
/// (`tg_data_key_retention_anchor_single_source`) dan dipetakan ke [`CryptoError::Store`].
pub async fn insert_retention_anchor(
    conn: &mut PgConnection,
    data_key_id: Uuid,
    retention_category: &str,
    retention_anchor_at: time::OffsetDateTime,
    created_by: Option<Uuid>,
) -> Result<(), CryptoError> {
    sqlx::query!(
        "INSERT INTO app.data_key_retention_anchor (data_key_id, retention_category, retention_anchor_at, created_by) \
         VALUES ($1, $2, $3, $4)",
        data_key_id,
        retention_category,
        retention_anchor_at,
        created_by,
    )
    .execute(conn)
    .await
    .map_err(|_| CryptoError::Store)?;
    Ok(())
}

/// Keadaan retensi DEK `data_key_id`: `(punya acuan retensi, sudah dimusnahkan)`. `None` bila baris tidak ada. Acuan
/// dihitung dari kolom `data_key.retention_anchor_at` maupun baris `data_key_retention_anchor` (satu sumber, §4.12).
pub async fn data_key_retention_state(
    conn: &mut PgConnection,
    data_key_id: Uuid,
) -> Result<Option<(bool, bool)>, CryptoError> {
    let row = sqlx::query!(
        r#"SELECT (dk.retention_anchor_at IS NOT NULL OR a.data_key_id IS NOT NULL) AS "anchored!",
                  (dk.shredded_at IS NOT NULL) AS "shredded!"
             FROM app.data_key dk
             LEFT JOIN app.data_key_retention_anchor a ON a.data_key_id = dk.id
            WHERE dk.id = $1"#,
        data_key_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(|_| CryptoError::Store)?;
    Ok(row.map(|r| (r.anchored, r.shredded)))
}

/// Dari `data_key_ids`, DEK yang **belum** punya acuan retensi (baik kolom `data_key.retention_anchor_at` maupun baris
/// `data_key_retention_anchor`; satu sumber, §4.12). Untuk pemindaian berhalaman oleh penulis acuan (misalnya job acuan
/// `consultation_unpaid`, ADR-038 butir 5); ID yang tidak ada tidak dikembalikan. Urutan menurut ID.
pub async fn unanchored_data_keys(
    conn: &mut PgConnection,
    data_key_ids: &[Uuid],
) -> Result<Vec<Uuid>, CryptoError> {
    if data_key_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar!(
        "SELECT dk.id FROM app.data_key dk \
          WHERE dk.id = ANY($1) AND dk.retention_anchor_at IS NULL \
            AND NOT EXISTS (SELECT 1 FROM app.data_key_retention_anchor a WHERE a.data_key_id = dk.id) \
          ORDER BY dk.id",
        data_key_ids,
    )
    .fetch_all(conn)
    .await
    .map_err(|_| CryptoError::Store)
}
