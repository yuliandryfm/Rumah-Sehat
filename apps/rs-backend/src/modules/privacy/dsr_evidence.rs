//! Berkas bukti pengerjaan permintaan hak subjek data (US-1603 AC7 "sistem tetap mencatat permintaan, tanggapan, bukti,
//! dan waktunya"; DD A17.4 `data_subject_request_response.evidence_file_id`, bucket `export`). Alur tiga langkah ADR-018
//! (pola bukti transfer US-1910 dan foto keluhan US-1103):
//!
//! 1. Petugas PDP meminta slot unggah ([`create_slot`]): JPG/PNG ≤ 5 MiB atau PDF ≤ 10 MiB (NFR-SEC-08), slot milik akun
//!    pemanggil, kuota slot per akun per jam (angka teknis, sama dengan bukti transfer).
//! 2. Browser mengunggah langsung ke object storage lewat URL bertanda tangan.
//! 3. Petugas PDP menyebut ID slot saat memutuskan (opsional). Isi divalidasi modul `platform` di luar transaksi
//!    ([`validate`]: jenis dari isi, foto dikode ulang tanpa metadata, PDF berkonten aktif ditolak), lalu `stored_file`
//!    (wadah retensi `data_subject_request` = permintaannya) ditulis di transaksi keputusan yang sama dengan tanggapan
//!    ([`record`]). Bila keputusan gagal, berkas tervalidasi dibuang ([`discard`]). Slot milik akun lain, kedaluwarsa,
//!    sudah dipakai, atau belum diunggah dijawab `422` per isian `evidence_upload_slot_id` yang sama (tanpa membedakan,
//!    KU-03), bukan `404` yang di endpoint keputusan berarti permintaannya tidak ada.
//!
//! **Unduh** ([`download_url`], ADR-018 butir 3): hanya Petugas PDP (`FileAccess::Staff`), URL berumur pendek setelah
//! E-05 atas berkas dengan subjek data = subjek permintaan di-commit. Bukti adalah catatan internal pengerjaan: tidak
//! tampil di detail permintaan pasien.
//!
//! Log tanpa data pribadi: hanya nama peristiwa, tanpa ID subjek, nomor permintaan, atau URL.

use super::dsr_service::Ctx;
use super::dsr_staff_repo as repo;
use super::dsr_staff_service::{client_ip, staff_context};
use super::error::RequestError;
use crate::modules::platform::api::{
    self as files, ContainerType, DownloadRequest, DownloadTicket, FileAccess, FileContainer,
    FileError, FileStorage, UploadPurpose, UploadSlotRequest, UploadTicket, ValidatedUpload,
};
use audit::Subject;
use authz::{AdminSubRole, Principal};
use envelope::FieldError;
use foundation::{Clock, Uuid};
use observability::security;
use sqlx::PgConnection;
use std::sync::Arc;
use std::time::Duration;

/// Pola rute slot unggah (security log batas laju).
pub(super) const SLOT_ROUTE: &str = "/backoffice/v1/data-subject-request-evidence-upload-slots";
/// Pola rute URL unduh (security log akses ditolak).
pub(super) const DOWNLOAD_ROUTE: &str =
    "/backoffice/v1/data-subject-requests/{request_id}/evidence-download-url";
/// Kuota slot unggah bukti per akun per jam (angka teknis, sama dengan bukti transfer Keuangan US-1910).
const SLOTS_PER_WINDOW: i64 = 30;
const SLOT_WINDOW: Duration = Duration::from_secs(3600);
/// Sub-peran yang boleh membuka bukti (sama dengan kebijakan rute permintaan staf).
const ROLES: &[AdminSubRole] = &[AdminSubRole::PrivacyOfficer];
/// Nama isian ID slot di badan keputusan.
pub(super) const SLOT_FIELD: &str = "evidence_upload_slot_id";

/// Galat berkas di luar langkah keputusan (slot dan unduh).
pub(super) fn file_error(e: FileError) -> RequestError {
    match e {
        FileError::NotFound => RequestError::NotFound,
        FileError::TooLarge => RequestError::PayloadTooLarge,
        FileError::UnsupportedType => RequestError::UnsupportedMediaType,
        FileError::Validation(v) => RequestError::Validation(v),
        FileError::StorageUnavailable | FileError::Busy => RequestError::Unavailable,
        FileError::Internal(what) => RequestError::Internal(what),
    }
}

fn slot_unavailable() -> RequestError {
    RequestError::Validation(vec![FieldError::new(
        SLOT_FIELD,
        "not_found",
        "Berkas bukti tidak ditemukan, belum diunggah, atau sudah kedaluwarsa. Unggah ulang berkasnya",
    )])
}

/// Galat berkas di langkah keputusan: slot yang tidak dapat dipakai menjadi galat isian `evidence_upload_slot_id`
/// (`404` di endpoint keputusan berarti permintaan tidak ada); ukuran dan jenis tetap `413`/`415`.
fn decision_file_error(e: FileError) -> RequestError {
    match e {
        FileError::NotFound | FileError::Validation(_) => slot_unavailable(),
        other => file_error(other),
    }
}

/// Langkah 1: slot unggah bukti untuk akun Petugas PDP pemanggil. Kuota per akun per jam terlampaui = `429`.
pub(super) async fn create_slot(
    ctx: &Ctx<'_>,
    storage: &FileStorage,
    principal: &Principal,
    content_type: String,
    size_bytes: u64,
) -> Result<UploadTicket, RequestError> {
    let account_id = principal.account_id();
    let recent = files::count_recent_upload_slots(
        ctx.pool,
        ctx.clock,
        account_id,
        UploadPurpose::DataSubjectRequestEvidence,
        SLOT_WINDOW,
    )
    .await
    .map_err(file_error)?;
    if recent >= SLOTS_PER_WINDOW {
        security::rate_limited(Some(account_id), SLOT_ROUTE);
        return Err(RequestError::RateLimited);
    }
    files::create_upload_slot(
        ctx.pool,
        ctx.clock,
        storage,
        UploadSlotRequest {
            owner_account_id: account_id,
            purpose: UploadPurpose::DataSubjectRequestEvidence,
            content_type,
            size_bytes,
        },
    )
    .await
    .map_err(file_error)
}

/// Langkah 3a (di luar transaksi): memvalidasi isi berkas pada slot milik pemanggil.
pub(super) async fn validate(
    ctx: &Ctx<'_>,
    storage: &FileStorage,
    principal: &Principal,
    slot_id: Uuid,
) -> Result<Arc<ValidatedUpload>, RequestError> {
    files::validate_upload(
        ctx.pool,
        ctx.clock,
        storage,
        principal.account_id(),
        slot_id,
        UploadPurpose::DataSubjectRequestEvidence,
    )
    .await
    .map(Arc::new)
    .map_err(decision_file_error)
}

/// Langkah 3b (di transaksi keputusan): memakai slot dan menulis `stored_file` berwadah permintaan. Mengembalikan ID
/// berkas untuk `data_subject_request_response.evidence_file_id`.
pub(super) async fn record(
    conn: &mut PgConnection,
    clock: &dyn Clock,
    upload: &ValidatedUpload,
    request_id: Uuid,
) -> Result<Uuid, RequestError> {
    files::record_stored_file(
        conn,
        clock,
        upload,
        Some(FileContainer {
            container_type: ContainerType::DataSubjectRequest,
            container_id: request_id,
        }),
    )
    .await
    .map_err(decision_file_error)
}

/// Membuang berkas tervalidasi yang tidak jadi dicatat (keputusan gagal). Kegagalan hanya dicatat di log: objek tetap
/// diklaim slot dan dibersihkan job pembersih (TD-17).
pub(super) async fn discard(
    clock: &dyn Clock,
    storage: &FileStorage,
    upload: Arc<ValidatedUpload>,
) {
    match Arc::try_unwrap(upload) {
        Ok(u) => {
            if files::discard_validated(clock, storage, u).await.is_err() {
                tracing::warn!("dsr_evidence_discard_failed");
            }
        }
        Err(_) => tracing::error!("dsr_evidence_upload_still_shared"),
    }
}

/// URL unduh bukti untuk Petugas PDP. Permintaan tidak ada atau tanpa bukti = `404`. E-05 (subjek = subjek permintaan)
/// di-commit modul `platform` sebelum URL diterbitkan; gagal mencatat = tanpa URL.
pub(super) async fn download_url(
    ctx: &Ctx<'_>,
    storage: &FileStorage,
    principal: &Principal,
    request_id: Uuid,
) -> Result<DownloadTicket, RequestError> {
    let Some(row) = repo::staff_request(ctx.pool, request_id).await? else {
        return Err(RequestError::NotFound);
    };
    let Some(file_id) = repo::evidence_file(ctx.pool, request_id).await? else {
        return Err(RequestError::NotFound);
    };
    let ip = client_ip(principal)?;
    files::issue_download_url(
        ctx.pool,
        ctx.clock,
        storage,
        principal,
        &staff_context(principal, ip),
        DownloadRequest {
            stored_file_id: file_id,
            purpose: UploadPurpose::DataSubjectRequestEvidence,
            route: DOWNLOAD_ROUTE,
            access: FileAccess::Staff {
                roles: ROLES,
                subject: Subject::care_recipient(row.care_recipient_id),
            },
        },
    )
    .await
    .map_err(file_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-1603 AC7 (slot bukti yang tidak dapat dipakai = 422 per isian, tanpa membedakan sebabnya; KU-03)
    #[test]
    fn unusable_evidence_slots_are_one_field_error() {
        for e in [
            FileError::NotFound,
            FileError::Validation(vec![FieldError::new(
                "upload_slot_id",
                "not_uploaded",
                "Berkas belum diunggah",
            )]),
        ] {
            match decision_file_error(e) {
                RequestError::Validation(v) => {
                    assert_eq!(v.len(), 1);
                    assert_eq!(v[0].field, SLOT_FIELD);
                    assert_eq!(v[0].code, "not_found");
                }
                other => panic!("{other:?}"),
            }
        }
        assert!(matches!(
            decision_file_error(FileError::TooLarge),
            RequestError::PayloadTooLarge
        ));
        assert!(matches!(
            decision_file_error(FileError::UnsupportedType),
            RequestError::UnsupportedMediaType
        ));
        assert!(matches!(
            decision_file_error(FileError::Busy),
            RequestError::Unavailable
        ));
    }
}
