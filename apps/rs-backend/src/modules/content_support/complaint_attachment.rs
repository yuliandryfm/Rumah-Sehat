//! Lampiran foto tiket keluhan (US-1103 AC1 "lampiran foto (opsional)", DD A16.5; menutup bagian lampiran
//! KEPUTUSAN-564/TD-94). Alur tiga langkah ADR-018 (pola foto KTP US-106 dan dokumen izin US-202):
//!
//! 1. Pasien meminta slot unggah foto ([`create_photo_slot`]): JPG/PNG ≤ 5 MiB (KEPUTUSAN-08), slot milik akun
//!    pemanggil, kuota slot per akun per jam (angka teknis).
//! 2. Klien mengunggah langsung ke object storage.
//! 3. Pasien menyebut ID slot saat membuat tiket atau membalas (paling banyak [`MAX_PHOTOS_PER_MESSAGE`] foto per
//!    pesan). Isi divalidasi modul `platform` di luar transaksi ([`validate_photos`]: jenis dari isi, foto dikode
//!    ulang tanpa metadata), lalu berkas (`stored_file`, wadah retensi `complaint_ticket`) dan baris lampiran
//!    ditulis di transaksi yang sama dengan pesannya ([`record_photos`]). Bila transaksi gagal, foto tervalidasi
//!    dibuang ([`discard_photos`]). Slot milik akun lain, kedaluwarsa, atau sudah dipakai = `404` yang sama (KU-03).
//!
//! **Unduh** (ADR-018 butir 3): URL unduh berumur pendek per lampiran. Pasien hanya untuk lampiran di tiketnya
//! sendiri (tiket pasien lain = `404` identik dengan tidak ada, dicatat E-05 gagal lewat jalur tiket); modul
//! `platform` memeriksa ulang bahwa berkas milik akun pemanggil (`FileAccess::Owner`, tanpa E-05 karena subjek data
//! sendiri). Layanan Pelanggan (US-1104) membuka foto dengan E-05 yang di-commit sebelum URL diterbitkan
//! (`FileAccess::Staff`, subjek = penerima layanan pemilik akun pasien; PRD §3.1/§7.1 "foto bukti klaim" dan DD
//! A16.5 "sensitivitas setara").
//!
//! Log tanpa data pribadi: hanya nama peristiwa, tanpa ID pasien, nomor tiket, atau URL.

use super::complaint_repo::{self as repo};
use super::complaint_service::{
    Ctx, owned_or_audit, owner_subject, require_patient, require_staff,
};
use super::error::ContentError;
use super::service::file_error;
use crate::modules::platform::api::{
    self as files, DownloadRequest, DownloadTicket, FileAccess, FileContainer, UploadPurpose,
    UploadSlotRequest, UploadTicket, ValidatedUpload,
};
use audit::{AuditContext, Source, SourceComponent};
use authz::{AdminSubRole, Principal};
use envelope::FieldError;
use foundation::{Uuid, new_id};
use observability::security;
use sqlx::PgConnection;
use std::collections::HashSet;
use std::time::Duration;
use time::OffsetDateTime;

/// Foto per pesan (angka teknis: PRD US-1103 AC1 tidak menetapkan jumlah; nilai bisnis `[TIDAK DIKETAHUI]`).
pub(super) const MAX_PHOTOS_PER_MESSAGE: usize = 3;
/// Kuota slot unggah foto keluhan per akun per jam (angka teknis, pola dokumen izin US-202 dan US-205).
const SLOTS_PER_WINDOW: i64 = 30;
const SLOT_WINDOW: Duration = Duration::from_secs(3600);
/// Sub-peran yang boleh membuka foto tiket (US-1104, sama dengan kebijakan rute tiket staf).
const STAFF_ROLES: &[AdminSubRole] = &[AdminSubRole::CustomerService];

fn photos_field(code: &str, message: &str) -> ContentError {
    ContentError::Validation(vec![FieldError::new(
        "photo_upload_slot_ids",
        code,
        message,
    )])
}

/// ID slot foto dari permintaan: paling banyak [`MAX_PHOTOS_PER_MESSAGE`], UUID, tanpa duplikat (`422` per field).
pub(super) fn parse_photo_slots(raw: &[String]) -> Result<Vec<Uuid>, ContentError> {
    if raw.len() > MAX_PHOTOS_PER_MESSAGE {
        return Err(photos_field("too_many", "Paling banyak 3 foto per pesan"));
    }
    let mut seen = HashSet::with_capacity(raw.len());
    let mut out = Vec::with_capacity(raw.len());
    for r in raw {
        let id = Uuid::parse_str(r)
            .map_err(|_| photos_field("invalid_format", "ID slot foto tidak valid"))?;
        if !seen.insert(id) {
            return Err(photos_field(
                "duplicate",
                "ID slot foto tidak boleh berulang",
            ));
        }
        out.push(id);
    }
    Ok(out)
}

/// Langkah 1: slot unggah foto keluhan untuk akun pasien pemanggil (JPG/PNG ≤ 5 MiB). Kuota per akun per jam
/// terlampaui = `429`.
pub(super) async fn create_photo_slot(
    ctx: &Ctx<'_>,
    principal: &Principal,
    route: &str,
    content_type: String,
    size_bytes: u64,
) -> Result<UploadTicket, ContentError> {
    let (account_id, _) = require_patient(ctx, principal).await?;
    let recent = files::count_recent_upload_slots(
        ctx.pool,
        ctx.clock,
        account_id,
        UploadPurpose::ComplaintPhoto,
        SLOT_WINDOW,
    )
    .await
    .map_err(file_error)?;
    if recent >= SLOTS_PER_WINDOW {
        security::rate_limited(Some(account_id), route);
        return Err(ContentError::RateLimited);
    }
    files::create_upload_slot(
        ctx.pool,
        ctx.clock,
        ctx.files,
        UploadSlotRequest {
            owner_account_id: account_id,
            purpose: UploadPurpose::ComplaintPhoto,
            content_type,
            size_bytes,
        },
    )
    .await
    .map_err(file_error)
}

/// Membuang foto tervalidasi yang tidak jadi dicatat. Kegagalan hanya dicatat di log: objek tetap diklaim slot dan
/// dibersihkan job pembersih (TD-17).
pub(super) async fn discard_photos(ctx: &Ctx<'_>, photos: Vec<ValidatedUpload>) {
    for p in photos {
        if files::discard_validated(ctx.clock, ctx.files, p)
            .await
            .is_err()
        {
            tracing::warn!("complaint_photo_discard_failed");
        }
    }
}

/// Langkah 3a (di luar transaksi, KEPUTUSAN-125): memvalidasi isi setiap foto milik `account_id`. Satu foto gagal =
/// semua foto yang sudah tervalidasi dibuang dan galatnya dikembalikan (pesan tidak dibuat sebagian).
pub(super) async fn validate_photos(
    ctx: &Ctx<'_>,
    account_id: Uuid,
    slots: &[Uuid],
) -> Result<Vec<ValidatedUpload>, ContentError> {
    let mut done = Vec::with_capacity(slots.len());
    for slot in slots {
        match files::validate_upload(
            ctx.pool,
            ctx.clock,
            ctx.files,
            account_id,
            *slot,
            UploadPurpose::ComplaintPhoto,
        )
        .await
        {
            Ok(u) => done.push(u),
            Err(e) => {
                discard_photos(ctx, done).await;
                return Err(file_error(e));
            }
        }
    }
    Ok(done)
}

/// Langkah 3b (di transaksi pesan): mencatat setiap foto sebagai `stored_file` berwadah tiket lalu sebagai lampiran
/// pesan `message_id`. Mengembalikan ID lampiran urut masukan.
pub(super) async fn record_photos(
    conn: &mut PgConnection,
    ctx: &Ctx<'_>,
    account_id: Uuid,
    ticket_id: Uuid,
    message_id: Uuid,
    now: OffsetDateTime,
    photos: &[ValidatedUpload],
) -> Result<Vec<Uuid>, ContentError> {
    let container = FileContainer {
        container_type: files::ContainerType::ComplaintTicket,
        container_id: ticket_id,
    };
    let mut ids = Vec::with_capacity(photos.len());
    for p in photos {
        let file_id = files::record_stored_file(&mut *conn, ctx.clock, p, Some(container))
            .await
            .map_err(file_error)?;
        let id = new_id();
        repo::insert_attachment(&mut *conn, id, now, account_id, message_id, file_id).await?;
        ids.push(id);
    }
    Ok(ids)
}

fn audit_context(
    principal: &Principal,
    component: SourceComponent,
) -> Result<AuditContext, ContentError> {
    // IP klien wajib (TD-22, gagal-tertutup): event akses (E-05 staf, atau E-05 gagal) tidak dapat ditulis tanpanya.
    let ip = principal
        .client_ip()
        .ok_or(ContentError::Internal("client_ip_missing"))?;
    Ok(AuditContext::new(
        principal.correlation_id(),
        Source::component(component).ip(ip),
    ))
}

/// URL unduh foto lampiran di tiket milik pasien pemanggil. Tiket pasien lain = `404` (E-05 gagal lewat jalur tiket);
/// lampiran yang bukan milik tiket itu = `404`.
pub(super) async fn patient_photo_url(
    ctx: &Ctx<'_>,
    principal: &Principal,
    route: &str,
    ticket_id: Uuid,
    attachment_id: Uuid,
) -> Result<DownloadTicket, ContentError> {
    let (_, patient_id) = require_patient(ctx, principal).await?;
    let context = audit_context(principal, SourceComponent::PatientApp)?;
    owned_or_audit(ctx, principal, ticket_id, patient_id).await?;
    let file_id = repo::attachment_file(ctx.pool, ticket_id, attachment_id)
        .await?
        .ok_or(ContentError::NotFound)?;
    files::issue_download_url(
        ctx.pool,
        ctx.clock,
        ctx.files,
        principal,
        &context,
        DownloadRequest {
            stored_file_id: file_id,
            purpose: UploadPurpose::ComplaintPhoto,
            route,
            access: FileAccess::Owner,
        },
    )
    .await
    .map_err(file_error)
}

/// URL unduh foto lampiran untuk Layanan Pelanggan (US-1104): E-05 atas berkas dengan subjek pemilik tiket, di-commit
/// sebelum URL diterbitkan (gagal mencatat = tanpa URL).
pub(super) async fn staff_photo_url(
    ctx: &Ctx<'_>,
    principal: &Principal,
    route: &str,
    ticket_id: Uuid,
    attachment_id: Uuid,
) -> Result<DownloadTicket, ContentError> {
    require_staff(principal)?;
    let context = audit_context(principal, SourceComponent::Backoffice)?;
    let header = repo::any_ticket(ctx.pool, ticket_id)
        .await?
        .ok_or(ContentError::NotFound)?;
    let file_id = repo::attachment_file(ctx.pool, ticket_id, attachment_id)
        .await?
        .ok_or(ContentError::NotFound)?;
    let subject = owner_subject(ctx, header.patient_id).await?;
    files::issue_download_url(
        ctx.pool,
        ctx.clock,
        ctx.files,
        principal,
        &context,
        DownloadRequest {
            stored_file_id: file_id,
            purpose: UploadPurpose::ComplaintPhoto,
            route,
            access: FileAccess::Staff {
                roles: STAFF_ROLES,
                subject,
            },
        },
    )
    .await
    .map_err(file_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-1103 AC1 (lampiran foto opsional, batas teknis per pesan)
    #[test]
    fn photo_slot_ids_are_bounded_unique_uuids() {
        assert_eq!(parse_photo_slots(&[]).unwrap(), Vec::<Uuid>::new());
        let a = new_id();
        let b = new_id();
        assert_eq!(
            parse_photo_slots(&[a.to_string(), b.to_string()]).unwrap(),
            vec![a, b]
        );
        let code = |r: Result<Vec<Uuid>, ContentError>| match r {
            Err(ContentError::Validation(f)) => f[0].code.clone(),
            other => panic!("{other:?}"),
        };
        let four: Vec<String> = (0..4).map(|_| new_id().to_string()).collect();
        assert_eq!(code(parse_photo_slots(&four)), "too_many");
        assert_eq!(code(parse_photo_slots(&["x".into()])), "invalid_format");
        assert_eq!(
            code(parse_photo_slots(&[a.to_string(), a.to_string()])),
            "duplicate"
        );
    }
}
