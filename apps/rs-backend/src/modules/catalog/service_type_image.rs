//! Gambar paket per jenis layanan (KEPUTUSAN-1471 `[USER]` Telegram 2026-12-07 01:55 UTC, TD-580): Super Admin
//! mengunggah satu gambar per jenis layanan di Master jenis layanan, dan gambar itu berlaku untuk semua rekanan yang
//! menyediakan layanan tersebut di kartu katalog korporat.
//!
//! - Unggah tiga langkah ADR-018: slot bertanda tangan berumur pendek, validasi isi (JPG/PNG ≤ 5 MiB, dikode ulang
//!   tanpa metadata) di luar transaksi, lalu satu transaksi yang memakai slot, memasang gambar, menghapus lunak gambar
//!   lama, dan menulis E-14 (`image_file_id` lama dan baru sebagai UUID, tanpa kunci objek). Gagal setelah validasi =
//!   berkas hasil kode ulang dibuang.
//! - Bucket `public_catalog` tetap privat: gambar disajikan backend (pola ADR-027 butir 5) hanya bila berkas adalah
//!   gambar yang sedang dipakai jenis layanan yang belum terhapus; untuk HR juga hanya jenis paket korporat. Selain itu
//!   404 yang sama (tidak membedakan gambar lama, jenis terhapus, dan ID tebakan).
//! - Tulis hanya Super Admin (KEPUTUSAN-577/578, pertahanan berlapis selain kebijakan rute).

use super::error::CatalogError;
use super::repo::{self, ServiceTypeRow};
use super::service::{
    SERVICE_TYPE_OBJECT, audit_context, audited, client_ip, event, require_super_admin,
};
use crate::modules::platform::api::{
    self as files, FileStorage, PublicFile, UploadPurpose, UploadSlotRequest, UploadTicket,
    ValidatedUpload,
};
use audit::{EventCode, FieldChange, Value};
use authz::{CorporateClientStatus, CorporateScope, Principal};
use foundation::{Clock, FixedClock, Uuid};
use observability::security;
use sqlx::PgPool;
use std::sync::Arc;

/// Rute slot unggah (untuk security log batas laju).
const SLOT_ROUTE: &str = "/backoffice/v1/service-types/{service_type_id}/image-upload-slots";
/// Kuota slot unggah gambar per akun per jam (sama dengan slot dokumen lain di modul ini; pengaman, bukan angka bisnis).
const SLOTS_PER_WINDOW: i64 = 30;
const SLOT_WINDOW: std::time::Duration = std::time::Duration::from_secs(3600);
/// Alasan hapus lunak berkas gambar lama (kode tetap, bukan teks bebas).
const REPLACED_REASON: &str = "service_type_image_replaced";
const REMOVED_REASON: &str = "service_type_image_removed";

/// Dependensi use case gambar jenis layanan.
pub(super) struct ImageDeps<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: Arc<dyn Clock>,
    pub(super) files: &'a FileStorage,
}

/// Slot unggah gambar paket untuk satu jenis layanan yang belum terhapus (404 bila tidak ada). Pemilik slot = akun
/// Super Admin pemanggil; jenis dan ukuran yang dinyatakan diperiksa platform (JPG/PNG ≤ 5 MiB).
pub(super) async fn create_image_slot(
    d: &ImageDeps<'_>,
    principal: &Principal,
    service_type_id: Uuid,
    content_type: String,
    size_bytes: u64,
) -> Result<UploadTicket, CatalogError> {
    require_super_admin(principal)?;
    repo::find_service_type(d.pool, service_type_id)
        .await?
        .ok_or(CatalogError::NotFound)?;
    let account_id = principal.account_id();
    let recent = files::count_recent_upload_slots(
        d.pool,
        d.clock.as_ref(),
        account_id,
        UploadPurpose::ServiceTypeImage,
        SLOT_WINDOW,
    )
    .await
    .map_err(CatalogError::File)?;
    if recent >= SLOTS_PER_WINDOW {
        security::rate_limited(Some(account_id), SLOT_ROUTE);
        return Err(CatalogError::RateLimited);
    }
    files::create_upload_slot(
        d.pool,
        d.clock.as_ref(),
        d.files,
        UploadSlotRequest {
            owner_account_id: account_id,
            purpose: UploadPurpose::ServiceTypeImage,
            content_type,
            size_bytes,
        },
    )
    .await
    .map_err(CatalogError::File)
}

async fn discard(d: &ImageDeps<'_>, upload: Arc<ValidatedUpload>) {
    match Arc::try_unwrap(upload) {
        Ok(u) => {
            if files::discard_validated(d.clock.as_ref(), d.files, u)
                .await
                .is_err()
            {
                // Objek tetap diklaim slot dan dibersihkan job pembersih (TD-17).
                tracing::warn!("service_type_image_discard_failed");
            }
        }
        Err(_) => tracing::error!("service_type_image_upload_still_shared"),
    }
}

/// Memasang gambar yang sudah diunggah ke jenis layanan (mengganti gambar lama bila ada). Jenis layanan diperiksa lebih
/// dulu supaya slot tidak terpakai untuk jenis yang tidak ada.
pub(super) async fn set_image(
    d: &ImageDeps<'_>,
    principal: &Principal,
    service_type_id: Uuid,
    upload_slot_id: Uuid,
) -> Result<ServiceTypeRow, CatalogError> {
    require_super_admin(principal)?;
    let ctx = audit_context(principal, client_ip(principal)?);
    repo::find_service_type(d.pool, service_type_id)
        .await?
        .ok_or(CatalogError::NotFound)?;
    let account_id = principal.account_id();
    let upload = Arc::new(
        files::validate_upload(
            d.pool,
            d.clock.as_ref(),
            d.files,
            account_id,
            upload_slot_id,
            UploadPurpose::ServiceTypeImage,
        )
        .await
        .map_err(CatalogError::File)?,
    );
    let now = d.clock.now();
    let tx_upload = Arc::clone(&upload);
    let tx_principal = principal.clone();
    let result = audit::in_audited_tx(d.pool, d.clock.as_ref(), move |conn| {
        Box::pin(async move {
            let clock = &FixedClock::new(now);
            let before = repo::lock_service_type(conn, service_type_id)
                .await?
                .ok_or(CatalogError::NotFound)?;
            let file_id = files::record_stored_file(conn, clock, &tx_upload, None)
                .await
                .map_err(CatalogError::File)?;
            if !repo::set_service_type_image(conn, service_type_id, account_id, Some(file_id))
                .await?
            {
                return Err(CatalogError::NotFound);
            }
            if let Some(old) = before.image_file_id {
                files::soft_delete_stored_file(conn, clock, old, account_id, REPLACED_REASON)
                    .await
                    .map_err(CatalogError::File)?;
            }
            let ev = event(
                EventCode::E14,
                "service_type_image_set",
                &tx_principal,
                &SERVICE_TYPE_OBJECT,
                service_type_id,
                vec![FieldChange::new(
                    "image_file_id",
                    before.image_file_id.map(Value::Uuid),
                    Some(Value::Uuid(file_id)),
                )],
                &ctx,
            )?;
            Ok((file_id, vec![ev]))
        })
    })
    .await;
    match audited(result) {
        Ok(file_id) => {
            drop(upload);
            tracing::info!(service_type_id = %service_type_id, stored_file_id = %file_id, "service_type_image_set");
        }
        Err(e) => {
            discard(d, upload).await;
            return Err(e);
        }
    }
    repo::find_service_type(d.pool, service_type_id)
        .await?
        .ok_or(CatalogError::NotFound)
}

/// Melepas gambar jenis layanan: kartu katalog kembali memakai ilustrasi bawaan. Jenis tanpa gambar = sukses tanpa
/// perubahan dan tanpa event.
pub(super) async fn remove_image(
    d: &ImageDeps<'_>,
    principal: &Principal,
    service_type_id: Uuid,
) -> Result<ServiceTypeRow, CatalogError> {
    require_super_admin(principal)?;
    let ctx = audit_context(principal, client_ip(principal)?);
    let account_id = principal.account_id();
    let now = d.clock.now();
    let tx_principal = principal.clone();
    let result = audit::in_audited_tx(d.pool, d.clock.as_ref(), move |conn| {
        Box::pin(async move {
            let clock = &FixedClock::new(now);
            let before = repo::lock_service_type(conn, service_type_id)
                .await?
                .ok_or(CatalogError::NotFound)?;
            let Some(old) = before.image_file_id else {
                return Err(CatalogError::Unchanged);
            };
            if !repo::set_service_type_image(conn, service_type_id, account_id, None).await? {
                return Err(CatalogError::NotFound);
            }
            files::soft_delete_stored_file(conn, clock, old, account_id, REMOVED_REASON)
                .await
                .map_err(CatalogError::File)?;
            let ev = event(
                EventCode::E14,
                "service_type_image_removed",
                &tx_principal,
                &SERVICE_TYPE_OBJECT,
                service_type_id,
                vec![FieldChange::new(
                    "image_file_id",
                    Some(Value::Uuid(old)),
                    None,
                )],
                &ctx,
            )?;
            Ok(((), vec![ev]))
        })
    })
    .await;
    match audited(result) {
        Ok(()) => {
            tracing::info!(service_type_id = %service_type_id, "service_type_image_removed");
        }
        Err(CatalogError::Unchanged) => {}
        Err(e) => return Err(e),
    }
    repo::find_service_type(d.pool, service_type_id)
        .await?
        .ok_or(CatalogError::NotFound)
}

async fn read(d: &ImageDeps<'_>, image_file_id: Uuid) -> Result<PublicFile, CatalogError> {
    files::read_public_catalog_file(d.pool, d.clock.as_ref(), d.files, image_file_id)
        .await
        .map_err(CatalogError::File)?
        .ok_or(CatalogError::NotFound)
}

/// Gambar yang sedang dipakai satu jenis layanan, untuk pratinjau di Master jenis layanan (admin yang dapat membaca
/// master). Jenis tanpa gambar atau terhapus = 404.
pub(super) async fn backoffice_image(
    d: &ImageDeps<'_>,
    service_type_id: Uuid,
) -> Result<PublicFile, CatalogError> {
    let row = repo::find_service_type(d.pool, service_type_id)
        .await?
        .ok_or(CatalogError::NotFound)?;
    let file_id = row.image_file_id.ok_or(CatalogError::NotFound)?;
    read(d, file_id).await
}

/// Gambar paket untuk kartu katalog HR perusahaan **Aktif** (pertahanan berlapis selain middleware, sama dengan
/// katalog). Hanya gambar yang sedang dipakai jenis paket korporat yang belum terhapus; selain itu 404 yang sama.
pub(super) async fn corporate_image(
    d: &ImageDeps<'_>,
    scope: &CorporateScope,
    image_file_id: Uuid,
) -> Result<PublicFile, CatalogError> {
    if scope.client_status() != CorporateClientStatus::Active {
        return Err(CatalogError::Forbidden);
    }
    if !repo::service_type_image_in_use(d.pool, image_file_id, true).await? {
        return Err(CatalogError::NotFound);
    }
    read(d, image_file_id).await
}
