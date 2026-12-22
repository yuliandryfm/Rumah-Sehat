//! Berkas buatan sistem (US-1604 AC1, ADR-018 butir 3-5): salinan data pribadi yang disusun backend, bukan unggahan
//! klien. Dua langkah seperti unggahan (KEPUTUSAN-125, panggilan jaringan di luar transaksi database):
//!
//! 1. [`upload_generated_file`] menulis objek ke bucket tujuan dengan nama UUID buatan aplikasi (prefiks `files/`,
//!    sama dengan berkas tervalidasi), di luar transaksi;
//! 2. [`record_generated_file`] menulis baris `stored_file` di transaksi pemanggil.
//!
//! Objek yang tidak jadi dicatat (transaksi pemanggil gagal) menjadi objek yatim di `files/` tanpa `stored_file` dan
//! dihapus rekonsiliasi bucket (`reconcile_bucket`, TD-17); tidak ada slot unggah yang mengklaimnya. Enkripsi berkas:
//! lapis penyedia (ADR-018 butir 5). Isi berkas tidak pernah dicatat di log.

use super::api::{FileContainer, FileStorage};
use super::domain::{FILES_PREFIX, UploadPurpose};
use super::error::FileError;
use super::repo;
use foundation::{Clock, Uuid, new_id};
use object_storage::ObjectStorageError;
use sqlx::PgConnection;
use std::fmt;
use time::OffsetDateTime;

/// Batas ukuran satu berkas buatan sistem (usulan teknis US-1604: jauh di atas salinan data satu subjek saat ini,
/// dan tetap di bawah batas kolom `stored_file.size_bytes` bertipe `integer`).
pub const MAX_GENERATED_FILE_BYTES: usize = 64 * 1024 * 1024;

/// Jenis berkas buatan sistem; nilai `mime_type` termasuk daftar CHECK `ck_stored_file_mime_type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeneratedFormat {
    /// JSON UTF-8 (`application/json`).
    Json,
}

impl GeneratedFormat {
    /// Nilai `mime_type`.
    pub const fn mime(self) -> &'static str {
        match self {
            Self::Json => "application/json",
        }
    }
}

/// Objek buatan sistem yang sudah tersimpan di object storage tetapi belum dicatat di `stored_file`.
#[must_use = "catat dengan record_generated_file; objek yang tidak dicatat dibersihkan rekonsiliasi bucket"]
pub struct GeneratedFile {
    purpose: UploadPurpose,
    object_key: String,
    format: GeneratedFormat,
    size_bytes: i32,
    sha256: [u8; crypto::SHA256_LEN],
    generated_at: OffsetDateTime,
}

impl fmt::Debug for GeneratedFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeneratedFile")
            .field("purpose", &self.purpose)
            .field("format", &self.format)
            .field("size_bytes", &self.size_bytes)
            .finish_non_exhaustive()
    }
}

/// Langkah 1: menulis `bytes` sebagai objek baru di bucket `purpose` (di luar transaksi database). Hanya untuk tujuan
/// tanpa jalur unggah klien ([`UploadPurpose::DataExport`]); tujuan lain = galat internal tanpa efek. Isi kosong atau
/// melebihi [`MAX_GENERATED_FILE_BYTES`] = galat internal tanpa efek.
pub async fn upload_generated_file(
    clock: &dyn Clock,
    storage: &FileStorage,
    purpose: UploadPurpose,
    format: GeneratedFormat,
    bytes: Vec<u8>,
) -> Result<GeneratedFile, FileError> {
    if purpose != UploadPurpose::DataExport {
        return Err(FileError::Internal("generated_file_purpose"));
    }
    if bytes.is_empty() || bytes.len() > MAX_GENERATED_FILE_BYTES {
        return Err(FileError::Internal("generated_file_size"));
    }
    let size_bytes =
        i32::try_from(bytes.len()).map_err(|_| FileError::Internal("generated_file_size"))?;
    let sha256 = crypto::sha256(&bytes);
    let object_key = format!("{FILES_PREFIX}{}", new_id().hyphenated());
    let now = clock.now();
    storage
        .store
        .put_object(
            &storage.bucket_name(purpose.bucket()),
            &object_key,
            format.mime(),
            bytes,
            now,
        )
        .await
        .map_err(|e| match e {
            ObjectStorageError::Unavailable | ObjectStorageError::Timeout => {
                FileError::StorageUnavailable
            }
            _ => FileError::Internal("object_storage"),
        })?;
    Ok(GeneratedFile {
        purpose,
        object_key,
        format,
        size_bytes,
        sha256,
        generated_at: now,
    })
}

/// Langkah 2: di transaksi pemanggil, menulis `stored_file` untuk objek dari [`upload_generated_file`]. `owner_account_id`
/// = akun subjek data yang boleh mengunduh (`FileAccess::Owner`); `actor_account_id` = akun yang memicu pembuatan
/// (`created_by`). Mengembalikan ID `stored_file`.
pub async fn record_generated_file(
    conn: &mut PgConnection,
    file: &GeneratedFile,
    owner_account_id: Uuid,
    actor_account_id: Uuid,
    container: Option<FileContainer>,
) -> Result<Uuid, FileError> {
    let id = new_id();
    repo::insert_stored_file(
        conn,
        &repo::NewStoredFile {
            id,
            actor_account_id: Some(actor_account_id),
            bucket: file.purpose.bucket().as_str(),
            object_key: &file.object_key,
            category: file.purpose.category(),
            owner_account_id: Some(owner_account_id),
            container_type: container.map(|c| c.container_type.as_str()),
            container_id: container.map(|c| c.container_id),
            mime_type: file.format.mime(),
            size_bytes: file.size_bytes,
            sha256: &file.sha256,
            validated_at: file.generated_at,
        },
    )
    .await
    .map_err(|_| FileError::Internal("database"))?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_json_uses_an_allowed_mime_type() {
        assert_eq!(GeneratedFormat::Json.mime(), "application/json");
    }
}
