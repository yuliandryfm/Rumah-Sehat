//! Use case modul `platform`: kesiapan (F1-T11), berkas unggahan (F1-T29, ADR-018; TD-17), dan URL unduh
//! (F1-T30).
//!
//! Berkas: tidak ada panggilan object storage selama transaksi database terbuka (KEPUTUSAN-125). Isi berkas,
//! URL bertanda tangan, dan kunci objek tidak pernah dicatat di log; yang dicatat hanya ID slot/berkas dan
//! kode alasan (ADR-010).
//!
//! Kunci objek (TD-17): unggahan mentah di `incoming/<uuid>` (kunci slot), hasil kode ulang di
//! `files/<uuid>`. Objek `files/` selalu diklaim di database (`upload_slot.sanitized_object_key`) sebelum
//! ditulis, sehingga rekonsiliasi dapat membedakan objek sah dari objek yatim.

use super::api::{
    DOWNLOAD_URL_TTL, DownloadRequest, DownloadTicket, FILE_RECONCILE_JOB, FileAccess,
    FileContainer, FileStorage, PartnerUploadSlotRequest, PublicFile, ReadinessCheck, ReasonCode,
    ReasonCodeUnavailable, ReconcileReport, SlotPurgeReport, UPLOAD_SLOT_PURGE_BATCH,
    UPLOAD_SLOT_PURGE_JOB, UPLOAD_SLOT_QUOTA_RETENTION, UPLOAD_SLOT_TOMBSTONE_GRACE,
    UploadInstruction, UploadMethod, UploadSlotRequest, UploadTicket, ValidatedUpload,
};
use super::domain::{
    ContentRejection, FILES_PREFIX, FileFormat, INCOMING_PREFIX, LogicalBucket, MAX_PHOTO_BYTES,
    SlotOwner, UploadPurpose, precheck_pdf, sanitize_photo,
};
use super::error::FileError;
use super::pdf::PdfVerdict;
use super::repo;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, ObjectPolicy, ObjectRef,
    Outcome, Subject, in_audited_tx,
};
use authz::{AccountType, Principal, visible_object};
use envelope::FieldError;
use foundation::{Clock, Uuid, new_id};
use object_storage::{GetOutcome, ObjectStorageError, ResponseHeaders, VersionListCursor};
use observability::security::{AccessDenial, access_denied};
use platform_jobs::{
    ClaimedJob, DedupeKey, ErrorCode, JobOutcome, JobPayload, JobType, MaxAttempts, NewJob, enqueue,
};
use sqlx::{PgConnection, PgPool};
use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use tokio::sync::OwnedSemaphorePermit;

/// Label use case untuk security log (tidak ada rute HTTP di task ini; endpoint dibuat modul pemakai).
const VALIDATE_ROUTE: &str = "platform.validate_upload";
/// Jumlah baris `stored_file` per halaman rekonsiliasi arah database → bucket.
const RECONCILE_DB_PAGE: i64 = 100;
/// Batas halaman daftar versi per prefiks per rekonsiliasi (pelindung putaran tanpa akhir; sisa kunci
/// diproses rekonsiliasi berikutnya).
const RECONCILE_MAX_PAGES: usize = 1000;
/// Percobaan maksimum job pemeliharaan berkas.
const MAINTENANCE_MAX_ATTEMPTS: i16 = 5;

/// Menjalankan semua pemeriksaan berurutan; mencatat nama yang gagal (tanpa detail) dan
/// mengembalikan `true` bila semuanya lulus (daftar kosong berarti siap).
pub(super) async fn is_ready(checks: &[Arc<dyn ReadinessCheck>]) -> bool {
    let mut ready = true;
    for c in checks {
        if !c.check().await {
            tracing::warn!(check = c.name(), "readiness_check_failed");
            ready = false;
        }
    }
    ready
}

fn db_error(_e: sqlx::Error) -> FileError {
    FileError::Internal("database")
}

fn storage_error(e: ObjectStorageError) -> FileError {
    match e {
        ObjectStorageError::Unavailable | ObjectStorageError::Timeout => {
            FileError::StorageUnavailable
        }
        _ => FileError::Internal("object_storage"),
    }
}

fn not_uploaded() -> FileError {
    FileError::Validation(vec![FieldError::new(
        "upload_slot_id",
        "not_uploaded",
        "Berkas belum diunggah",
    )])
}

/// Berkas mentah tidak ditemukan sebelum slot diklaim. Slot dibaca ulang (TD-2022): bila sejak dibaca slot sudah
/// diklaim atau dipakai, validasi bersamaan atas slot yang sama sudah menang dan menghapus berkas mentahnya, jadi
/// jawabannya sama dengan klaim yang kalah ([`FileError::NotFound`]), bukan "belum diunggah" yang menyuruh klien
/// mengunggah ulang. Slot yang masih kosong = memang belum diunggah.
async fn missing_original(pool: &PgPool, slot_id: Uuid) -> FileError {
    match repo::find_slot(pool, slot_id).await {
        Ok(Some(s)) if s.consumed_at.is_none() && s.sanitized_object_key.is_none() => {
            not_uploaded()
        }
        Ok(_) => FileError::NotFound,
        Err(e) => db_error(e),
    }
}

fn grace() -> Result<time::Duration, FileError> {
    time::Duration::try_from(UPLOAD_SLOT_TOMBSTONE_GRACE).map_err(|_| FileError::Internal("grace"))
}

/// Permit validasi foto (TD-17): diambil sebelum isi berkas diunduh, dengan batas tunggu antrean supaya
/// permintaan tidak menumpuk tanpa batas saat semua permit terpakai (→ 503).
pub(super) async fn acquire_validation_permit(
    storage: &FileStorage,
) -> Result<OwnedSemaphorePermit, FileError> {
    match tokio::time::timeout(
        storage.queue_timeout,
        Arc::clone(&storage.permits).acquire_owned(),
    )
    .await
    {
        Ok(Ok(permit)) => Ok(permit),
        Ok(Err(_)) => Err(FileError::Internal("validation_permit")),
        Err(_) => {
            tracing::warn!("file_validation_queue_timeout");
            Err(FileError::Busy)
        }
    }
}

pub(super) async fn create_upload_slot(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    request: UploadSlotRequest,
) -> Result<UploadTicket, FileError> {
    create_slot(
        pool,
        clock,
        storage,
        SlotOwner::Account(request.owner_account_id),
        request.purpose,
        &request.content_type,
        request.size_bytes,
    )
    .await
}

pub(super) async fn create_partner_upload_slot(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    request: PartnerUploadSlotRequest,
) -> Result<UploadTicket, FileError> {
    create_slot(
        pool,
        clock,
        storage,
        SlotOwner::Partner(request.owner_partner_id),
        request.purpose,
        &request.content_type,
        request.size_bytes,
    )
    .await
}

/// Slot unggah untuk `owner`. Tujuan milik jenis pemilik lain (unggahan rekanan lewat jalur akun atau sebaliknya)
/// ditolak seperti jenis tidak didukung.
async fn create_slot(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    owner: SlotOwner,
    purpose: UploadPurpose,
    content_type: &str,
    size_bytes: u64,
) -> Result<UploadTicket, FileError> {
    if !owner.may_use(purpose) {
        return Err(FileError::UnsupportedType);
    }
    let format = FileFormat::from_mime(content_type)
        .filter(|f| purpose.allows(*f))
        .ok_or(FileError::UnsupportedType)?;
    // Tanpa pemeriksa PDF, PDF tidak dapat dijamin aman (ADR-018 butir 6): ditolak sejak slot (gagal-tertutup).
    if format == FileFormat::Pdf && storage.pdf_inspector.is_none() {
        return Err(FileError::UnsupportedType);
    }
    if size_bytes == 0 {
        return Err(FileError::Validation(vec![FieldError::new(
            "size_bytes",
            "out_of_range",
            "Ukuran berkas tidak valid",
        )]));
    }
    let max = purpose.max_size_for(format);
    if size_bytes > max {
        return Err(FileError::TooLarge);
    }
    let max_i32 = i32::try_from(max).map_err(|_| FileError::Internal("max_size_bytes"))?;
    let now = clock.now();
    let ttl =
        time::Duration::try_from(storage.slot_ttl).map_err(|_| FileError::Internal("slot_ttl"))?;
    let expires_at = now
        .checked_add(ttl)
        .ok_or(FileError::Internal("slot_ttl"))?;
    let id = new_id();
    let object_key = format!("{INCOMING_PREFIX}{}", new_id().hyphenated());
    let bucket = purpose.bucket();
    repo::insert_slot(
        pool,
        &repo::NewSlot {
            id,
            created_at: now,
            expires_at,
            owner,
            bucket: bucket.as_str(),
            object_key: &object_key,
            allowed_mime_type: format.mime(),
            max_size_bytes: max_i32,
        },
    )
    .await
    .map_err(db_error)?;

    let physical = storage.bucket_name(bucket);
    let presigner = storage.store.presigner();
    let instruction = match storage.upload_method {
        UploadMethod::Post => {
            let p = presigner
                .presign_post(
                    &physical,
                    &object_key,
                    format.mime(),
                    max,
                    now,
                    storage.slot_ttl,
                )
                .map_err(storage_error)?;
            UploadInstruction::Post {
                url: p.url,
                fields: p.fields,
            }
        }
        UploadMethod::Put => {
            let p = presigner
                .presign_put(
                    &physical,
                    &object_key,
                    format.mime(),
                    size_bytes,
                    now,
                    storage.slot_ttl,
                )
                .map_err(storage_error)?;
            UploadInstruction::Put {
                url: p.url,
                headers: p.headers,
            }
        }
    };
    tracing::info!(upload_slot_id = %id, "upload_slot_created");
    Ok(UploadTicket {
        upload_slot_id: id,
        expires_at,
        instruction,
    })
}

/// Menghapus objek mentah slot beserta semua versinya; kegagalan dicatat (pembersih mencoba lagi nanti).
async fn purge_original(
    clock: &dyn Clock,
    storage: &FileStorage,
    physical: &str,
    key: &str,
    slot_id: Uuid,
) -> bool {
    match storage
        .store
        .delete_all_versions(physical, key, clock.now())
        .await
    {
        Ok(()) => true,
        Err(e) => {
            tracing::error!(upload_slot_id = %slot_id, error = %e, "upload_object_purge_failed");
            false
        }
    }
}

/// Menghapus hasil kode ulang beserta semua versinya; kegagalan dicatat.
async fn purge_sanitized(
    clock: &dyn Clock,
    storage: &FileStorage,
    physical: &str,
    key: &str,
    slot_id: Uuid,
) -> bool {
    match storage
        .store
        .delete_all_versions(physical, key, clock.now())
        .await
    {
        Ok(()) => true,
        Err(e) => {
            tracing::error!(upload_slot_id = %slot_id, error = %e, "sanitized_object_purge_failed");
            false
        }
    }
}

/// Berkas ditolak (413/415): slot ditutup sebagai tombstone (URL lama masih berlaku sampai kedaluwarsa,
/// sehingga baris tidak dihapus sekarang), lalu berkas mentah dihapus beserta semua versinya.
async fn reject(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    slot: &repo::SlotRow,
    physical: &str,
    reason: ContentRejection,
) -> FileError {
    tracing::warn!(upload_slot_id = %slot.id, reason = reason.as_str(), "upload_rejected");
    if repo::close_slot(pool, slot.id, clock.now()).await.is_err() {
        // Pesan galat sqlx tidak dicatat (dapat memuat teks query/nilai, coding-standards §3.4).
        tracing::error!(upload_slot_id = %slot.id, "upload_slot_close_failed");
    }
    purge_original(clock, storage, physical, &slot.object_key, slot.id).await;
    match reason {
        ContentRejection::TooLarge => FileError::TooLarge,
        ContentRejection::UnsupportedType | ContentRejection::ActiveContent => {
            FileError::UnsupportedType
        }
    }
}

/// Membatalkan klaim hasil kode ulang yang gagal diselesaikan: objek `files/` dihapus (bila gagal, slot
/// tetap mengklaimnya sehingga pembersih yang menghapus), lalu klaim dilepas supaya validasi dapat diulang.
async fn abandon_claim(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    slot_id: Uuid,
    physical: &str,
    sanitized_key: &str,
) {
    if purge_sanitized(clock, storage, physical, sanitized_key, slot_id).await
        && repo::release_claim(pool, slot_id, sanitized_key)
            .await
            .is_err()
    {
        tracing::error!(upload_slot_id = %slot_id, "upload_slot_release_failed");
    }
}

pub(super) async fn validate_upload(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    owner: SlotOwner,
    upload_slot_id: Uuid,
    purpose: UploadPurpose,
) -> Result<ValidatedUpload, FileError> {
    if !owner.may_use(purpose) {
        return Err(FileError::NotFound);
    }
    let slot = repo::find_slot(pool, upload_slot_id)
        .await
        .map_err(db_error)?
        .ok_or(FileError::NotFound)?;
    let (owner_account_id, owner_partner_id) = owner.columns();
    if slot.owner_account_id != owner_account_id || slot.owner_partner_id != owner_partner_id {
        // Percobaan memakai slot milik akun/rekanan lain: 404 seperti slot tidak ada (KU-03) + security log.
        access_denied(
            owner_account_id,
            VALIDATE_ROUTE,
            AccessDenial::ForeignResourceId,
        );
        return Err(FileError::NotFound);
    }
    // Tombstone (sudah dipakai/ditolak) dan slot yang sudah divalidasi tidak dapat divalidasi lagi;
    // slot kedaluwarsa dibersihkan job pembersih (TD-17), bukan di jalur permintaan.
    if slot.consumed_at.is_some()
        || slot.sanitized_object_key.is_some()
        || slot.expires_at <= clock.now()
    {
        return Err(FileError::NotFound);
    }
    let declared = FileFormat::from_mime(&slot.allowed_mime_type)
        .filter(|f| purpose.allows(*f))
        .ok_or(FileError::NotFound)?;
    let max = purpose.max_size_for(declared);
    if slot.bucket != purpose.bucket().as_str()
        || u64::try_from(slot.max_size_bytes).ok() != Some(max)
    {
        return Err(FileError::NotFound);
    }
    let physical = storage.bucket_name(purpose.bucket());
    let store = &storage.store;

    // Ukuran dulu lewat HEAD (KEPUTUSAN-234), tanpa mengunduh berkas yang terlalu besar.
    match store
        .head_object(&physical, &slot.object_key, clock.now())
        .await
        .map_err(storage_error)?
    {
        None => return Err(missing_original(pool, slot.id).await),
        Some(size) if size > max => {
            return Err(reject(
                pool,
                clock,
                storage,
                &slot,
                &physical,
                ContentRejection::TooLarge,
            )
            .await);
        }
        Some(_) => {}
    }
    let max_usize = usize::try_from(max).map_err(|_| FileError::Internal("max_size_bytes"))?;
    if declared == FileFormat::Pdf {
        return validate_pdf(pool, clock, storage, &slot, owner, purpose, &physical, max).await;
    }

    // Permit sebelum isi diunduh (TD-17): isi + dekode + kode ulang dibatasi semaphore dengan batas tunggu.
    let permit = acquire_validation_permit(storage).await?;
    let original = match store
        .get_object(&physical, &slot.object_key, max_usize, clock.now())
        .await
        .map_err(storage_error)?
    {
        GetOutcome::NotFound => return Err(missing_original(pool, slot.id).await),
        GetOutcome::TooLarge => {
            drop(permit);
            return Err(reject(
                pool,
                clock,
                storage,
                &slot,
                &physical,
                ContentRejection::TooLarge,
            )
            .await);
        }
        GetOutcome::Body(b) => b,
    };
    // Dekode + kode ulang di thread blocking; permit dilepas saat thread selesai
    // (domain::MAX_DECODED_BYTES).
    let sanitized = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        sanitize_photo(&original, declared, max)
    })
    .await
    .map_err(|_| FileError::Internal("validation_task"))?;
    let sanitized = match sanitized {
        Ok(s) => s,
        Err(reason) => return Err(reject(pool, clock, storage, &slot, &physical, reason).await),
    };
    let object_key = format!("{FILES_PREFIX}{}", new_id().hyphenated());
    // Klaim sebelum objek ditulis: objek `files/` tidak pernah ada tanpa catatan di database, dan dari
    // validasi bersamaan atas slot yang sama hanya satu yang menang.
    if !repo::claim_slot(pool, slot.id, owner, &object_key, clock.now())
        .await
        .map_err(db_error)?
    {
        return Err(FileError::NotFound);
    }
    store_validated(
        pool, clock, storage, &slot, owner, purpose, &physical, object_key, sanitized,
    )
    .await
}

/// Hasil pemeriksaan isi PDF.
enum PdfCheck {
    /// Aman: isi asli disimpan apa adanya.
    Safe(Vec<u8>),
    /// Ditolak karena isi.
    Rejected(ContentRejection),
}

/// Unduh, pemeriksaan awal, dan pemeriksaan konten aktif satu PDF. Izin konkurensi diambil sebelum unduh dan
/// **dipindahkan ke task yang menjalankan pemeriksa**: bila permintaan dibatalkan (klien memutus, batas waktu),
/// task tetap berjalan sampai proses pemeriksa selesai atau dihentikan dan baru itu izin dilepas, sehingga
/// jumlah proses qpdf serentak tidak pernah melebihi batas konkurensi (review T1 F1-T102).
async fn pdf_check(
    clock: &dyn Clock,
    storage: &FileStorage,
    slot: &repo::SlotRow,
    physical: &str,
    max: u64,
) -> Result<PdfCheck, FileError> {
    let Some(inspector) = storage.pdf_inspector.clone() else {
        return Ok(PdfCheck::Rejected(ContentRejection::UnsupportedType));
    };
    let max_usize = usize::try_from(max).map_err(|_| FileError::Internal("max_size_bytes"))?;
    let permit = acquire_validation_permit(storage).await?;
    let original = match storage
        .store
        .get_object(physical, &slot.object_key, max_usize, clock.now())
        .await
        .map_err(storage_error)?
    {
        GetOutcome::NotFound => return Err(not_uploaded()),
        GetOutcome::TooLarge => return Ok(PdfCheck::Rejected(ContentRejection::TooLarge)),
        GetOutcome::Body(b) => b,
    };
    if let Err(reason) = precheck_pdf(&original, max) {
        return Ok(PdfCheck::Rejected(reason));
    }
    let original = Arc::new(original);
    let task_bytes = Arc::clone(&original);
    let handle = tokio::spawn(async move {
        let _permit = permit;
        inspector.inspect(&task_bytes).await
    });
    let verdict = handle
        .await
        .map_err(|_| FileError::Internal("pdf_inspect_task"))?;
    match verdict {
        PdfVerdict::Safe => Ok(PdfCheck::Safe(
            Arc::try_unwrap(original).unwrap_or_else(|shared| (*shared).clone()),
        )),
        PdfVerdict::ActiveContent | PdfVerdict::Unreadable => {
            Ok(PdfCheck::Rejected(ContentRejection::ActiveContent))
        }
        // Pemeriksa tidak berjalan: bukan salah berkas, jadi tidak ditolak dan tidak dihapus; klien dapat
        // mengonfirmasi ulang selama slot berlaku.
        PdfVerdict::Unavailable => {
            tracing::error!(upload_slot_id = %slot.id, "pdf_inspector_unavailable");
            Err(FileError::StorageUnavailable)
        }
    }
}

/// Validasi PDF (F1-T102). Slot **diklaim atomik lebih dulu** (`UPDATE` bersyarat pada `sanitized_object_key`):
/// satu slot hanya diperiksa sekali pada satu waktu, permintaan paralel atas slot yang sama dijawab `404`
/// tanpa mengunduh atau menjalankan pemeriksa lagi. Kegagalan bukan-isi (pemeriksa mati, object storage
/// bermasalah, belum diunggah) melepas klaim sehingga konfirmasi dapat diulang; permintaan yang dibatalkan
/// meninggalkan klaim sampai slot kedaluwarsa dan dibersihkan (klien membuat slot baru).
#[allow(clippy::too_many_arguments)] // konteks satu alur validasi
async fn validate_pdf(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    slot: &repo::SlotRow,
    owner: SlotOwner,
    purpose: UploadPurpose,
    physical: &str,
    max: u64,
) -> Result<ValidatedUpload, FileError> {
    let object_key = format!("{FILES_PREFIX}{}", new_id().hyphenated());
    if !repo::claim_slot(pool, slot.id, owner, &object_key, clock.now())
        .await
        .map_err(db_error)?
    {
        return Err(FileError::NotFound);
    }
    let bytes = match pdf_check(clock, storage, slot, physical, max).await {
        Ok(PdfCheck::Safe(bytes)) => bytes,
        Ok(PdfCheck::Rejected(reason)) => {
            return Err(reject(pool, clock, storage, slot, physical, reason).await);
        }
        Err(e) => {
            abandon_claim(pool, clock, storage, slot.id, physical, &object_key).await;
            return Err(e);
        }
    };
    store_validated(
        pool,
        clock,
        storage,
        slot,
        owner,
        purpose,
        physical,
        object_key,
        super::domain::SanitizedPhoto {
            bytes,
            format: FileFormat::Pdf,
        },
    )
    .await
}

/// Menulis hasil validasi ke `files/<uuid>` (yang sudah diklaim slot) dan menghapus berkas asli beserta semua
/// versinya; gagal di tengah melepas klaim dan membuang hasil sehingga konfirmasi dapat diulang.
#[allow(clippy::too_many_arguments)] // konteks satu alur validasi
async fn store_validated(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    slot: &repo::SlotRow,
    owner: SlotOwner,
    purpose: UploadPurpose,
    physical: &str,
    object_key: String,
    sanitized: super::domain::SanitizedPhoto,
) -> Result<ValidatedUpload, FileError> {
    let store = &storage.store;
    let size_bytes =
        i32::try_from(sanitized.bytes.len()).map_err(|_| FileError::Internal("size_bytes"))?;
    let sha256 = crypto::sha256(&sanitized.bytes);
    let format = sanitized.format;
    if let Err(e) = store
        .put_object(
            physical,
            &object_key,
            format.mime(),
            sanitized.bytes,
            clock.now(),
        )
        .await
    {
        abandon_claim(pool, clock, storage, slot.id, physical, &object_key).await;
        return Err(storage_error(e));
    }
    // Berkas asli (dengan metadata) dihapus beserta semua versinya; bila gagal, hasil kode ulang ikut
    // dibuang dan klaim dilepas sehingga konfirmasi dapat diulang.
    if let Err(e) = store
        .delete_all_versions(physical, &slot.object_key, clock.now())
        .await
    {
        tracing::error!(upload_slot_id = %slot.id, error = %e, "upload_object_purge_failed");
        abandon_claim(pool, clock, storage, slot.id, physical, &object_key).await;
        return Err(storage_error(e));
    }
    tracing::info!(upload_slot_id = %slot.id, "upload_validated");
    Ok(ValidatedUpload {
        upload_slot_id: slot.id,
        owner,
        purpose,
        object_key,
        format,
        size_bytes,
        sha256,
        validated_at: clock.now(),
        settled: AtomicBool::new(false),
    })
}

pub(super) async fn record_stored_file(
    conn: &mut PgConnection,
    clock: &dyn Clock,
    upload: &ValidatedUpload,
    container: Option<FileContainer>,
) -> Result<Uuid, FileError> {
    upload.mark_settled();
    let SlotOwner::Account(account) = upload.owner else {
        return Err(FileError::Internal("upload_owner"));
    };
    record(conn, clock, upload, Some(account), Some(account), container).await
}

pub(super) async fn record_partner_stored_file(
    conn: &mut PgConnection,
    clock: &dyn Clock,
    upload: &ValidatedUpload,
    owner_account_id: Option<Uuid>,
    container: Option<FileContainer>,
) -> Result<Uuid, FileError> {
    upload.mark_settled();
    let SlotOwner::Partner(_) = upload.owner else {
        return Err(FileError::Internal("upload_owner"));
    };
    // Dicatat oleh sistem rekanan (tanpa akun pelaku); pemilik = akun subjek data yang boleh mengunduh.
    record(conn, clock, upload, None, owner_account_id, container).await
}

async fn record(
    conn: &mut PgConnection,
    clock: &dyn Clock,
    upload: &ValidatedUpload,
    actor_account_id: Option<Uuid>,
    owner_account_id: Option<Uuid>,
    container: Option<FileContainer>,
) -> Result<Uuid, FileError> {
    if !repo::consume_slot(
        conn,
        upload.upload_slot_id,
        upload.owner,
        &upload.object_key,
        clock.now(),
    )
    .await
    .map_err(db_error)?
    {
        return Err(FileError::NotFound);
    }
    let id = new_id();
    repo::insert_stored_file(
        conn,
        &repo::NewStoredFile {
            id,
            actor_account_id,
            bucket: upload.purpose.bucket().as_str(),
            object_key: &upload.object_key,
            category: upload.purpose.category(),
            owner_account_id,
            container_type: container.map(|c| c.container_type.as_str()),
            container_id: container.map(|c| c.container_id),
            mime_type: upload.format.mime(),
            size_bytes: upload.size_bytes,
            sha256: &upload.sha256,
            validated_at: upload.validated_at,
        },
    )
    .await
    .map_err(db_error)?;
    Ok(id)
}

pub(super) async fn soft_delete_stored_file(
    conn: &mut PgConnection,
    clock: &dyn Clock,
    stored_file_id: Uuid,
    by: Uuid,
    reason: &str,
) -> Result<(), FileError> {
    if repo::soft_delete_file(conn, stored_file_id, by, reason, clock.now())
        .await
        .map_err(db_error)?
    {
        Ok(())
    } else {
        Err(FileError::NotFound)
    }
}

pub(super) async fn count_recent_upload_slots(
    pool: &PgPool,
    clock: &dyn Clock,
    owner_account_id: Uuid,
    purpose: UploadPurpose,
    window: std::time::Duration,
) -> Result<i64, FileError> {
    let window =
        time::Duration::try_from(window).map_err(|_| FileError::Internal("slot_window"))?;
    let since = clock
        .now()
        .checked_sub(window)
        .ok_or(FileError::Internal("slot_window"))?;
    repo::count_slots_since(pool, owner_account_id, purpose.bucket().as_str(), since)
        .await
        .map_err(db_error)
}

pub(super) async fn active_reason_codes(
    conn: &mut PgConnection,
    context: &str,
) -> Result<Vec<ReasonCode>, ReasonCodeUnavailable> {
    repo::active_reason_codes(conn, context)
        .await
        .map_err(|_| ReasonCodeUnavailable)
}

pub(super) async fn discard_validated(
    clock: &dyn Clock,
    storage: &FileStorage,
    upload: ValidatedUpload,
) -> Result<(), FileError> {
    upload.mark_settled();
    let physical = storage.bucket_name(upload.purpose.bucket());
    storage
        .store
        .delete_all_versions(&physical, &upload.object_key, clock.now())
        .await
        .map_err(storage_error)
}

pub(super) async fn release_partner_upload(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    upload: ValidatedUpload,
) -> Result<(), FileError> {
    upload.mark_settled();
    let SlotOwner::Partner(_) = upload.owner else {
        return Err(FileError::Internal("upload_owner"));
    };
    // Transaksi pemanggil ternyata ter-commit (galat saat commit): berkas sudah tercatat, jangan disentuh. Tidak dapat
    // memeriksa = biarkan apa adanya (slot tetap mengklaim objeknya, pembersih yang memutuskan, TD-17).
    if repo::sanitized_recorded(pool, &upload.object_key)
        .await
        .map_err(db_error)?
    {
        return Ok(());
    }
    let physical = storage.bucket_name(upload.purpose.bucket());
    let store = &storage.store;
    let slot = repo::find_slot(pool, upload.upload_slot_id)
        .await
        .map_err(db_error)?;
    let restorable = slot.filter(|s| {
        s.consumed_at.is_none() && s.sanitized_object_key.as_deref() == Some(&upload.object_key)
    });
    let Some(slot) = restorable else {
        // Klaim sudah tidak dipegang unggahan ini: cukup buang hasil validasi.
        return discard_validated(clock, storage, upload).await;
    };
    let max = usize::try_from(upload.size_bytes).map_err(|_| FileError::Internal("size_bytes"))?;
    // Isi PDF tervalidasi = isi asli (tanpa kode ulang): dikembalikan ke kunci mentah slot supaya validasi dapat diulang.
    let restored = match store
        .get_object(&physical, &upload.object_key, max, clock.now())
        .await
    {
        Ok(GetOutcome::Body(bytes)) => store
            .put_object(
                &physical,
                &slot.object_key,
                upload.format.mime(),
                bytes,
                clock.now(),
            )
            .await
            .is_ok(),
        _ => false,
    };
    if !restored {
        // Tidak dapat dikembalikan: slot ditutup (tombstone) supaya kiriman ulang langsung mendapat "slot tidak dapat
        // dipakai" alih-alih "coba lagi" sampai slot kedaluwarsa; objeknya dibersihkan pembersih bila hapus gagal.
        tracing::warn!(upload_slot_id = %slot.id, "partner_upload_restore_failed");
        close_after_failed_release(pool, clock, slot.id).await;
        return discard_validated(clock, storage, upload).await;
    }
    if let Err(e) = store
        .delete_all_versions(&physical, &upload.object_key, clock.now())
        .await
    {
        close_after_failed_release(pool, clock, slot.id).await;
        return Err(storage_error(e));
    }
    if !repo::release_claim(pool, slot.id, &upload.object_key)
        .await
        .map_err(db_error)?
    {
        tracing::warn!(upload_slot_id = %slot.id, "partner_upload_claim_not_released");
    }
    Ok(())
}

/// Menutup slot yang klaimnya tidak dapat dilepas dengan bersih (pelepasan unggahan rekanan gagal di tengah).
async fn close_after_failed_release(pool: &PgPool, clock: &dyn Clock, slot_id: Uuid) {
    if repo::close_slot(pool, slot_id, clock.now()).await.is_err() {
        tracing::error!(upload_slot_id = %slot_id, "upload_slot_close_failed");
    }
}

pub(super) async fn partner_upload_in_validation(
    pool: &PgPool,
    clock: &dyn Clock,
    owner_partner_id: Uuid,
    upload_slot_id: Uuid,
) -> Result<bool, FileError> {
    repo::slot_open(
        pool,
        upload_slot_id,
        SlotOwner::Partner(owner_partner_id),
        clock.now(),
    )
    .await
    .map_err(db_error)
}

pub(super) async fn purge_expired_upload_slots(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    limit: u16,
) -> Result<SlotPurgeReport, FileError> {
    let cutoff = clock
        .now()
        .checked_sub(grace()?)
        .ok_or(FileError::Internal("grace"))?;
    let quota_cutoff = clock
        .now()
        .checked_sub(
            time::Duration::try_from(UPLOAD_SLOT_QUOTA_RETENTION)
                .map_err(|_| FileError::Internal("quota_retention"))?,
        )
        .ok_or(FileError::Internal("quota_retention"))?;
    let rows = repo::expired_slots(pool, cutoff, quota_cutoff, i64::from(limit))
        .await
        .map_err(db_error)?;
    let mut report = SlotPurgeReport::default();
    for row in rows {
        let Some(bucket) = LogicalBucket::parse(&row.bucket) else {
            tracing::error!(upload_slot_id = %row.id, "upload_slot_bucket_unknown");
            report.failed += 1;
            continue;
        };
        let physical = storage.bucket_name(bucket);
        // Objek mentah: URL unggah sudah kedaluwarsa + jeda, jadi penghapusan ini final.
        if !purge_original(clock, storage, &physical, &row.object_key, row.id).await {
            report.failed += 1;
            continue;
        }
        // Hasil kode ulang yang tidak pernah dicatat (transaksi pemanggil gagal, proses mati, atau
        // ValidatedUpload dibuang tanpa discard_validated).
        if let Some(key) = row.sanitized_object_key.as_deref()
            && !row.recorded
            && !purge_sanitized(clock, storage, &physical, key, row.id).await
        {
            report.failed += 1;
            continue;
        }
        match repo::delete_expired_slot(pool, row.id, cutoff, quota_cutoff).await {
            Ok(_) => report.purged += 1,
            Err(_) => {
                tracing::error!(upload_slot_id = %row.id, "upload_slot_delete_failed");
                report.failed += 1;
            }
        }
    }
    if report.purged > 0 || report.failed > 0 {
        tracing::info!(
            purged = report.purged,
            failed = report.failed,
            "upload_slots_purged"
        );
    }
    Ok(report)
}

/// Kunci yang ada di `keys` tetapi tidak di `known`.
fn unknown_keys(keys: Vec<String>, known: &[String]) -> Vec<String> {
    keys.into_iter().filter(|k| !known.contains(k)).collect()
}

/// Menghapus objek yatim di bawah satu prefiks. `known` mengembalikan kunci yang masih tercatat.
async fn reconcile_prefix(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    physical: &str,
    prefix: &str,
    report: &mut ReconcileReport,
) -> Result<(), FileError> {
    let mut cursor: Option<VersionListCursor> = None;
    for _ in 0..RECONCILE_MAX_PAGES {
        let page = storage
            .store
            .list_version_keys(physical, prefix, cursor.as_ref(), clock.now())
            .await
            .map_err(storage_error)?;
        if !page.keys.is_empty() {
            let known = if prefix == INCOMING_PREFIX {
                repo::known_incoming_keys(pool, &page.keys).await
            } else {
                repo::known_file_keys(pool, &page.keys).await
            }
            .map_err(db_error)?;
            for key in unknown_keys(page.keys, &known) {
                match storage
                    .store
                    .delete_all_versions(physical, &key, clock.now())
                    .await
                {
                    Ok(()) => report.orphans_deleted += 1,
                    Err(e) => {
                        tracing::error!(prefix, error = %e, "orphan_object_purge_failed");
                        report.orphans_failed += 1;
                    }
                }
            }
        }
        match page.next {
            Some(next) => cursor = Some(next),
            None => return Ok(()),
        }
    }
    tracing::warn!(prefix, "reconcile_page_limit_reached");
    Ok(())
}

pub(super) async fn reconcile_bucket(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    bucket: LogicalBucket,
) -> Result<ReconcileReport, FileError> {
    let physical = storage.bucket_name(bucket);
    let mut report = ReconcileReport::default();
    for prefix in [INCOMING_PREFIX, FILES_PREFIX] {
        reconcile_prefix(pool, clock, storage, &physical, prefix, &mut report).await?;
    }
    // Arah database → bucket: berkas tercatat yang objeknya hilang (integritas; tidak mengubah data).
    let mut after: Option<Uuid> = None;
    loop {
        let rows = repo::live_files_page(pool, bucket.as_str(), after, RECONCILE_DB_PAGE)
            .await
            .map_err(db_error)?;
        let Some(last) = rows.last() else {
            break;
        };
        after = Some(last.id);
        for row in &rows {
            let present = storage
                .store
                .head_object(&physical, &row.object_key, clock.now())
                .await
                .map_err(storage_error)?;
            if present.is_none() {
                tracing::error!(stored_file_id = %row.id, "stored_file_object_missing");
                report.missing_objects += 1;
            }
        }
    }
    tracing::info!(
        bucket = bucket.as_str(),
        orphans_deleted = report.orphans_deleted,
        orphans_failed = report.orphans_failed,
        missing_objects = report.missing_objects,
        "file_bucket_reconciled"
    );
    Ok(report)
}

/// Kebijakan audit objek `stored_file` (dokumen: hanya nama field, PRD §7.3). Akses baca tidak mengubah
/// field, sehingga daftar field kosong.
static STORED_FILE_POLICY: ObjectPolicy = ObjectPolicy::clinical_or_document("stored_file", &[]);
/// Kebijakan audit berkas dokumen perusahaan (F1-T104, KEPUTUSAN-304): jenis objek sendiri supaya
/// pengecualian subjek E-05 di `audit::check_payload` hanya berlaku untuk berkas ini (dengan `tenant_id`).
static CORPORATE_DOCUMENT_FILE_POLICY: ObjectPolicy =
    ObjectPolicy::clinical_or_document(audit::CORPORATE_DOCUMENT_OBJECT_TYPE, &[]);
/// Kebijakan audit berkas bukti transfer mutasi bank (US-1910 AC8, KEPUTUSAN-1551): jenis objek sendiri supaya
/// pengecualian subjek E-05 hanya berlaku untuk berkas ini.
static BANK_TRANSFER_PROOF_FILE_POLICY: ObjectPolicy =
    ObjectPolicy::clinical_or_document(audit::BANK_TRANSFER_PROOF_OBJECT_TYPE, &[]);
/// Kebijakan objek audit dokumen kepemilikan rekening settlement klinik (US-1923; E-05 tanpa subjek, tenant = rekanan).
static PARTNER_BANK_DOCUMENT_FILE_POLICY: ObjectPolicy =
    ObjectPolicy::clinical_or_document(audit::PARTNER_BANK_DOCUMENT_OBJECT_TYPE, &[]);
static PARTNER_LICENSE_DOCUMENT_FILE_POLICY: ObjectPolicy =
    ObjectPolicy::clinical_or_document(audit::PARTNER_LICENSE_DOCUMENT_OBJECT_TYPE, &[]);
/// Nama aksi E-05 membuka berkas.
const FILE_OPENED_ACTION: &str = "stored_file_opened";
/// Nama aksi E-12 mengunduh berkas dokumen perusahaan oleh HR perusahaan itu (F1-T102).
const FILE_DOWNLOADED_ACTION: &str = "stored_file_downloaded";
/// Kode alasan E-05 hasil gagal.
const ACCESS_DENIED_REASON: &str = "access_denied";
/// Percobaan menulis E-05 hasil gagal (coding-standards §4.4 butir 3: "dicoba ulang").
const DENIED_AUDIT_ATTEMPTS: usize = 3;
/// `Cache-Control` URL unduh: tidak disimpan cache peramban atau perantara.
const DOWNLOAD_CACHE_CONTROL: &str = "private, no-store";

fn audit_error<E>(_e: AuditedTxError<E>) -> FileError {
    FileError::Internal("audit")
}

fn actor(principal: &Principal) -> Result<Actor, FileError> {
    let account_type =
        Code::new(principal.account_type().as_str()).map_err(|_| FileError::Internal("actor"))?;
    let roles = principal
        .sub_roles()
        .iter()
        .map(|r| Code::new(r.as_str()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| FileError::Internal("actor"))?;
    Ok(Actor::account(principal.account_id(), account_type, roles))
}

/// Subjek data dan tenant event E-05 menurut dasar akses: berkas pasien bersubjek penerima layanan; berkas
/// perusahaan (badan usaha, bukan subjek data pribadi) tanpa subjek, dengan tenant = perusahaan (ADR-028
/// butir 1; DD B1 `tenant_id`).
fn audit_scope(access: FileAccess) -> (Option<Subject>, Option<Uuid>) {
    match access {
        FileAccess::Owner => (None, None),
        FileAccess::CorporateHr {
            corporate_client_id,
        } => (None, Some(corporate_client_id)),
        FileAccess::Staff { subject, .. } => (Some(subject), None),
        FileAccess::StaffCorporate {
            corporate_client_id,
            ..
        } => (None, Some(corporate_client_id)),
        FileAccess::StaffFinance { .. } => (None, None),
        FileAccess::StaffPartner { partner_id, .. }
        | FileAccess::StaffPartnerLicense { partner_id, .. } => (None, Some(partner_id)),
    }
}

fn file_event(
    principal: &Principal,
    audit: &AuditContext,
    file_id: Uuid,
    access: FileAccess,
    outcome: Outcome,
) -> Result<AuditEvent, FileError> {
    let (subject, tenant) = audit_scope(access);
    let policy = match access {
        FileAccess::StaffCorporate { .. } | FileAccess::CorporateHr { .. } => {
            &CORPORATE_DOCUMENT_FILE_POLICY
        }
        FileAccess::StaffFinance { .. } => &BANK_TRANSFER_PROOF_FILE_POLICY,
        FileAccess::StaffPartner { .. } => &PARTNER_BANK_DOCUMENT_FILE_POLICY,
        FileAccess::StaffPartnerLicense { .. } => &PARTNER_LICENSE_DOCUMENT_FILE_POLICY,
        FileAccess::Owner | FileAccess::Staff { .. } => &STORED_FILE_POLICY,
    };
    // E-05: dibuka pihak selain subjek data; E-12: unduhan HR atas dokumen perusahaannya sendiri (PRD §7.1).
    let (code, action_name) = match access {
        FileAccess::CorporateHr { .. } => (EventCode::E12, FILE_DOWNLOADED_ACTION),
        _ => (EventCode::E05, FILE_OPENED_ACTION),
    };
    let action = Code::new(action_name).map_err(|_| FileError::Internal("audit_action"))?;
    let mut event = AuditEvent::new(
        code,
        action,
        actor(principal)?,
        ObjectRef::with_uuid(policy, file_id),
    )
    .outcome(outcome)
    .context(audit);
    if let Some(s) = subject {
        event = event.subject(s);
    }
    if let Some(t) = tenant {
        event = event.tenant(t);
    }
    Ok(event)
}

async fn write_events(
    pool: &PgPool,
    clock: &dyn Clock,
    events: Vec<AuditEvent>,
) -> Result<(), AuditedTxError<Infallible>> {
    in_audited_tx(pool, clock, move |_conn| {
        Box::pin(async move { Ok::<_, Infallible>(((), events)) })
    })
    .await
}

/// Percobaan akses yang ditolak atas berkas yang ada: E-05 hasil gagal di transaksi tersendiri, dicoba
/// ulang; kegagalan tidak mengubah jawaban 404 (coding-standards §4.4 butir 3).
async fn record_denied(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    audit: &AuditContext,
    file_id: Uuid,
    access: FileAccess,
) {
    let Ok(reason) = Code::new(ACCESS_DENIED_REASON) else {
        return;
    };
    for _ in 0..DENIED_AUDIT_ATTEMPTS {
        let Ok(event) = file_event(
            principal,
            audit,
            file_id,
            access,
            Outcome::failure(reason.clone()),
        ) else {
            break;
        };
        if write_events(pool, clock, vec![event]).await.is_ok() {
            return;
        }
    }
    tracing::error!(stored_file_id = %file_id, "file_access_denied_audit_failed");
}

fn extension(mime: &str) -> &'static str {
    match mime {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "application/pdf" => "pdf",
        "text/csv" => "csv",
        "application/json" => "json",
        _ => "bin",
    }
}

fn may_access(principal: &Principal, access: FileAccess, file: &repo::FileForDownload) -> bool {
    match access {
        FileAccess::Owner => file.owner_account_id == Some(principal.account_id()),
        // Relasi berkas ke perusahaan pemanggil sudah diputuskan modul pemanggil (keanggotaan dari sesi).
        FileAccess::CorporateHr { .. } => principal.account_type() == AccountType::CorporateAdmin,
        FileAccess::Staff { roles, .. }
        | FileAccess::StaffCorporate { roles, .. }
        | FileAccess::StaffFinance { roles }
        | FileAccess::StaffPartner { roles, .. }
        | FileAccess::StaffPartnerLicense { roles, .. } => {
            principal.account_type() == AccountType::RsAdmin
                && roles.iter().any(|r| principal.has_sub_role(*r))
        }
    }
}

pub(super) async fn issue_download_url(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    principal: &Principal,
    audit: &AuditContext,
    request: DownloadRequest<'_>,
) -> Result<DownloadTicket, FileError> {
    issue_download_url_with(pool, clock, storage, principal, audit, request, None).await
}

pub(super) async fn issue_download_url_with(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    principal: &Principal,
    audit: &AuditContext,
    request: DownloadRequest<'_>,
    hook: Option<super::api::DownloadTxHook>,
) -> Result<DownloadTicket, FileError> {
    let purpose = request.purpose;
    let found = repo::find_file_for_download(pool, request.stored_file_id)
        .await
        .map_err(db_error)?
        // Berkas kategori atau bucket lain diperlakukan seperti tidak ada (tanpa security log: bukan
        // percobaan atas objek milik pihak lain lewat endpoint ini).
        .filter(|f| f.category == purpose.category() && f.bucket == purpose.bucket().as_str());
    let exists = found.is_some();
    let file = match visible_object(principal, request.route, found, |f| {
        may_access(principal, request.access, f)
    }) {
        Ok(f) => f,
        Err(_) => {
            if exists {
                record_denied(
                    pool,
                    clock,
                    principal,
                    audit,
                    request.stored_file_id,
                    request.access,
                )
                .await;
            }
            return Err(FileError::NotFound);
        }
    };
    if matches!(
        request.access,
        FileAccess::Staff { .. }
            | FileAccess::StaffCorporate { .. }
            | FileAccess::StaffFinance { .. }
            | FileAccess::StaffPartner { .. }
            | FileAccess::StaffPartnerLicense { .. }
            | FileAccess::CorporateHr { .. }
    ) {
        let event = file_event(
            principal,
            audit,
            file.id,
            request.access,
            Outcome::success(),
        )?;
        // E-05 di-commit sebelum URL dibuat; gagal → akses ditolak (coding-standards §4.4 butir 2). Penulisan
        // tambahan pemanggil (A32-T13b) ikut transaksi yang sama, sebelum event.
        match hook {
            None => write_events(pool, clock, vec![event])
                .await
                .map_err(audit_error)?,
            Some(hook) => in_audited_tx(pool, clock, move |conn| {
                Box::pin(async move {
                    hook(conn).await?;
                    Ok::<_, FileError>(((), vec![event]))
                })
            })
            .await
            .map_err(|e| match e {
                AuditedTxError::Work(e) => e,
                other => audit_error(other),
            })?,
        }
    } else if hook.is_some() {
        return Err(FileError::Internal("download_hook_without_audit"));
    }
    let bucket = LogicalBucket::parse(&file.bucket).ok_or(FileError::Internal("bucket"))?;
    let disposition = format!(
        "attachment; filename=\"{}.{}\"",
        file.id.hyphenated(),
        extension(&file.mime_type)
    );
    let presigned = storage
        .store
        .presigner()
        .presign_get(
            &storage.bucket_name(bucket),
            &file.object_key,
            &ResponseHeaders {
                content_type: &file.mime_type,
                content_disposition: &disposition,
                cache_control: DOWNLOAD_CACHE_CONTROL,
            },
            clock.now(),
            DOWNLOAD_URL_TTL,
        )
        .map_err(storage_error)?;
    tracing::info!(stored_file_id = %file.id, "download_url_issued");
    Ok(DownloadTicket {
        url: presigned.url,
        expires_at: presigned.expires_at,
        mime_type: file.mime_type,
        size_bytes: file.size_bytes,
    })
}

fn job_error(_e: platform_jobs::JobError) -> FileError {
    FileError::Internal("job")
}

pub(super) async fn enqueue_file_maintenance(
    pool: &PgPool,
    clock: &dyn Clock,
) -> Result<(), FileError> {
    let now = clock.now();
    let attempts = MaxAttempts::new(MAINTENANCE_MAX_ATTEMPTS).map_err(job_error)?;
    let purge = NewJob::new(
        JobType::new(UPLOAD_SLOT_PURGE_JOB).map_err(job_error)?,
        JobPayload::new(),
        now,
        attempts,
    )
    .dedupe_key(DedupeKey::parse(UPLOAD_SLOT_PURGE_JOB).map_err(job_error)?);
    enqueue(pool, &purge).await.map_err(job_error)?;
    for bucket in LogicalBucket::ALL {
        let job = NewJob::new(
            JobType::new(FILE_RECONCILE_JOB).map_err(job_error)?,
            JobPayload::new()
                .with_code("bucket", bucket.as_str())
                .map_err(job_error)?,
            now,
            attempts,
        )
        .dedupe_key(
            DedupeKey::parse(&format!("{FILE_RECONCILE_JOB}:{}", bucket.as_str()))
                .map_err(job_error)?,
        );
        enqueue(pool, &job).await.map_err(job_error)?;
    }
    Ok(())
}

/// Kode galat job tetap (diuji sah di unit test). Bila tetap tidak sah, job ditandai selesai dan galat
/// dicatat: job pemeliharaan diantrekan ulang berkala, jadi tidak ada pekerjaan yang hilang.
fn outcome(code: &str, retryable: bool) -> JobOutcome {
    match ErrorCode::new(code) {
        Ok(c) if retryable => JobOutcome::Retry(c),
        Ok(c) => JobOutcome::Fail(c),
        Err(_) => {
            tracing::error!("file_maintenance_error_code_invalid");
            JobOutcome::Succeeded
        }
    }
}

fn retry(code: &str) -> JobOutcome {
    outcome(code, true)
}

fn fail(code: &str) -> JobOutcome {
    outcome(code, false)
}

fn maintenance_error_code(e: &FileError) -> &'static str {
    match e {
        FileError::StorageUnavailable | FileError::Busy => "object_storage_unavailable",
        _ => "file_maintenance_failed",
    }
}

pub(super) async fn run_file_maintenance_job(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    job: &ClaimedJob,
) -> JobOutcome {
    let Ok(payload) = job.payload() else {
        return fail(ErrorCode::INVALID_PAYLOAD);
    };
    match job.job_type().as_str() {
        UPLOAD_SLOT_PURGE_JOB => {
            match purge_expired_upload_slots(pool, clock, storage, UPLOAD_SLOT_PURGE_BATCH).await {
                // Sisa slot (lebih dari satu batch atau yang gagal) diproses putaran job berikutnya.
                Ok(r) if r.failed == 0 => JobOutcome::Succeeded,
                Ok(_) => retry("upload_slot_purge_incomplete"),
                Err(e) => retry(maintenance_error_code(&e)),
            }
        }
        FILE_RECONCILE_JOB => {
            let Some(bucket) = payload.code("bucket").and_then(LogicalBucket::parse) else {
                return fail(ErrorCode::INVALID_PAYLOAD);
            };
            match reconcile_bucket(pool, clock, storage, bucket).await {
                Ok(r) if r.orphans_failed == 0 => JobOutcome::Succeeded,
                Ok(_) => retry("orphan_purge_incomplete"),
                Err(e) => retry(maintenance_error_code(&e)),
            }
        }
        _ => fail("unknown_job_type"),
    }
}

pub(super) async fn read_public_content_file(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    stored_file_id: Uuid,
) -> Result<Option<PublicFile>, FileError> {
    read_public_file(
        pool,
        clock,
        storage,
        LogicalBucket::PublicContent,
        stored_file_id,
    )
    .await
}

pub(super) async fn read_public_catalog_file(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    stored_file_id: Uuid,
) -> Result<Option<PublicFile>, FileError> {
    read_public_file(
        pool,
        clock,
        storage,
        LogicalBucket::PublicCatalog,
        stored_file_id,
    )
    .await
}

/// Berkas tervalidasi di bucket tanpa data pribadi (`public_content`, `public_catalog`; ADR-018 butir 1) untuk
/// disajikan backend. Bucket lain bukan masukan sah (galat internal, bukan pembacaan).
async fn read_public_file(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    bucket: LogicalBucket,
    stored_file_id: Uuid,
) -> Result<Option<PublicFile>, FileError> {
    if !matches!(
        bucket,
        LogicalBucket::PublicContent | LogicalBucket::PublicCatalog
    ) {
        return Err(FileError::Internal("public_bucket"));
    }
    let Some(row) = repo::find_public_file(pool, bucket.as_str(), stored_file_id)
        .await
        .map_err(db_error)?
    else {
        return Ok(None);
    };
    let Some(format) = FileFormat::from_mime(&row.mime_type) else {
        return Ok(None);
    };
    // Batas baca = ukuran tercatat (hasil kode ulang), dibatasi batas foto x2 sebagai pengaman memori.
    let max = usize::try_from(row.size_bytes)
        .ok()
        .zip(usize::try_from(MAX_PHOTO_BYTES.saturating_mul(2)).ok())
        .map(|(size, cap)| size.min(cap))
        .ok_or(FileError::Internal("size_bytes"))?;
    let physical = storage.bucket_name(bucket);
    match storage
        .store
        .get_object(&physical, &row.object_key, max, clock.now())
        .await
        .map_err(storage_error)?
    {
        GetOutcome::Body(bytes) => Ok(Some(PublicFile {
            mime_type: format.mime(),
            bytes,
        })),
        GetOutcome::NotFound => {
            tracing::error!(stored_file_id = %stored_file_id, bucket = bucket.as_str(), "public_file_object_missing");
            Ok(None)
        }
        GetOutcome::TooLarge => Err(FileError::Internal("public_file_size")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_keys_keeps_only_untracked() {
        let keys = vec!["files/a".to_string(), "files/b".to_string()];
        assert_eq!(
            unknown_keys(keys, &["files/b".to_string()]),
            vec!["files/a".to_string()]
        );
    }

    #[test]
    fn stored_file_audit_policy_is_a_valid_document_policy() {
        assert!(STORED_FILE_POLICY.validate().is_ok());
        assert_eq!(STORED_FILE_POLICY.object_type(), "stored_file");
        assert!(CORPORATE_DOCUMENT_FILE_POLICY.validate().is_ok());
        assert!(BANK_TRANSFER_PROOF_FILE_POLICY.validate().is_ok());
        assert_eq!(
            BANK_TRANSFER_PROOF_FILE_POLICY.object_type(),
            "bank_transfer_proof_file"
        );
        assert!(PARTNER_BANK_DOCUMENT_FILE_POLICY.validate().is_ok());
        assert!(PARTNER_LICENSE_DOCUMENT_FILE_POLICY.validate().is_ok());
        assert_eq!(
            PARTNER_LICENSE_DOCUMENT_FILE_POLICY.object_type(),
            "partner_license_document_file"
        );
        assert_eq!(
            PARTNER_BANK_DOCUMENT_FILE_POLICY.object_type(),
            "partner_bank_document_file"
        );
        assert_eq!(
            CORPORATE_DOCUMENT_FILE_POLICY.object_type(),
            "corporate_document_file"
        );
        assert!(Code::new(FILE_OPENED_ACTION).is_ok());
        assert!(Code::new(ACCESS_DENIED_REASON).is_ok());
    }

    #[test]
    fn download_extension_follows_validated_mime_type() {
        assert_eq!(extension("image/jpeg"), "jpg");
        assert_eq!(extension("image/png"), "png");
        assert_eq!(extension("application/pdf"), "pdf");
        assert_eq!(extension("text/html"), "bin");
    }

    #[test]
    fn tombstone_grace_is_fifteen_minutes() {
        assert_eq!(grace().ok(), Some(time::Duration::minutes(15)));
    }

    #[test]
    fn maintenance_job_codes_are_valid() {
        for code in [
            "upload_slot_purge_incomplete",
            "orphan_purge_incomplete",
            "object_storage_unavailable",
            "file_maintenance_failed",
            "unknown_job_type",
        ] {
            assert!(ErrorCode::new(code).is_ok(), "{code}");
        }
        assert!(JobType::new(UPLOAD_SLOT_PURGE_JOB).is_ok());
        assert!(JobType::new(FILE_RECONCILE_JOB).is_ok());
        for b in LogicalBucket::ALL {
            assert!(DedupeKey::parse(&format!("{FILE_RECONCILE_JOB}:{}", b.as_str())).is_ok());
        }
    }
}
