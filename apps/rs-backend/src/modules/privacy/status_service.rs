//! Keadaan persetujuan pasien untuk banner aplikasi (`GET /patient/v1/consent-status`) dan teks versi terjadwal
//! berikutnya (`GET /patient/v1/consent-texts/upcoming`); US-104 AC4 bagian "pemberitahuan perubahan beserta tanggal
//! berlakunya sebelum tanggal itu" (Pasal 21 ayat (2) UU PDP) dan "setelah tanggal berlaku, setujui versi baru";
//! wireframe A13 layar 5 (teks akan diperbarui, persetujuan ditarik, setujui versi baru untuk memesan); TD-709
//! (status pemrosesan untuk aplikasi). T1 persetujuan EP-16.
//!
//! - Hanya baca, tanpa audit: membaca keadaan persetujuan sendiri bukan aksi sensitif di katalog E-01..E-18 (sama
//!   dengan daftar persetujuan milik sendiri, `records_service`).
//! - Subjek selalu pasien akun pemanggil (tanpa ID di path, KU-03); akun tanpa data pasien = `404` `3001`.
//! - Versi berlaku dan versi terjadwal dipilih menurut jam server aplikasi (`Clock`, KEPUTUSAN-131), aturan sama
//!   dengan `GET /patient/v1/consent-texts/current` dan `POST /patient/v1/consents`. Teks draf di production: versi
//!   berlaku = `503` (KEPUTUSAN-289); versi terjadwal yang masih draf tidak diumumkan.
//! - "Versi berlaku sudah disetujui" = setiap butir wajib versi itu punya bukti terakhir `granted` di tingkat pasien
//!   (bukan ditarik); butir opsional tidak menentukan.
//!
//! Tidak pernah mencatat ID pasien atau versi di application log.

use super::domain::ConsentType;
use super::error::{PrivacyError, RequestError};
use super::repo;
use super::service::{ActiveConsentText, DraftPolicy, active_text, upcoming_text};
use crate::modules::profile::api::{self as profile, ProcessingStatus, ProcessingStatusError};
use authz::{AccountType, Principal};
use foundation::{Clock, Uuid};
use sqlx::PgPool;
use time::OffsetDateTime;

/// Ringkasan satu versi teks (tanpa isi).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct VersionSummary {
    pub(super) version_id: Uuid,
    pub(super) version_label: String,
    pub(super) effective_from: OffsetDateTime,
}

impl VersionSummary {
    fn of(t: &ActiveConsentText) -> Self {
        Self {
            version_id: t.version_id,
            version_label: t.version_label.clone(),
            effective_from: t.effective_from,
        }
    }
}

/// Keadaan persetujuan pasien akun pemanggil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ConsentStatusView {
    /// Status pemrosesan data (US-1601 AC2 "Persetujuan ditarik", US-1603 AC6 "Pemrosesan dibatasi").
    pub(super) processing_status: ProcessingStatus,
    /// Versi teks pemrosesan data yang berlaku sekarang.
    pub(super) current: VersionSummary,
    /// Semua butir wajib versi berlaku disetujui dan tidak ditarik (US-104 AC4, AC5).
    pub(super) current_accepted: bool,
    /// Versi terjadwal berikutnya yang sudah terbit, bila ada (US-104 AC4).
    pub(super) upcoming: Option<VersionSummary>,
}

fn text_error(e: PrivacyError) -> RequestError {
    match e {
        PrivacyError::Unavailable | PrivacyError::RateLimited => RequestError::Unavailable,
        PrivacyError::Internal(what) => RequestError::Internal(what),
    }
}

/// Keadaan persetujuan pasien akun pemanggil. Akun bukan pasien atau tanpa data pasien = `404`; belum ada versi
/// berlaku (atau draf di production) = `503`.
pub(super) async fn own_status(
    pool: &PgPool,
    clock: &dyn Clock,
    drafts: DraftPolicy,
    principal: &Principal,
) -> Result<ConsentStatusView, RequestError> {
    if principal.account_type() != AccountType::Patient {
        return Err(RequestError::NotFound);
    }
    let patient_id = profile::patient_id_of_account(pool, principal.account_id())
        .await
        .map_err(|e| match e {
            profile::ProfileError::Database => RequestError::Unavailable,
            _ => RequestError::Internal("profile_lookup"),
        })?
        .ok_or(RequestError::NotFound)?;
    let now = clock.now();
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| RequestError::Unavailable)?;
    let processing_status = profile::processing_status(&mut conn, patient_id)
        .await
        .map_err(|e| match e {
            ProcessingStatusError::Database => RequestError::Unavailable,
            ProcessingStatusError::NotFound => RequestError::NotFound,
            ProcessingStatusError::Corrupt => RequestError::Internal("processing_status_corrupt"),
        })?
        .ok_or(RequestError::NotFound)?;
    let current = active_text(&mut conn, ConsentType::PatientDataProcessing, now, drafts)
        .await
        .map_err(text_error)?
        .ok_or_else(|| {
            tracing::error!("consent_text_missing");
            RequestError::Unavailable
        })?;
    let missing = repo::missing_required_grants(&mut conn, current.version_id, patient_id)
        .await
        .map_err(|_| RequestError::Unavailable)?;
    let upcoming = upcoming_text(&mut conn, ConsentType::PatientDataProcessing, now, drafts)
        .await
        .map_err(text_error)?;
    Ok(ConsentStatusView {
        processing_status,
        current: VersionSummary::of(&current),
        current_accepted: missing == 0,
        upcoming: upcoming.as_ref().map(VersionSummary::of),
    })
}

/// Teks lengkap versi terjadwal berikutnya untuk "Baca perubahan" (US-104 AC4). Tidak ada versi terjadwal = `404`.
/// Isinya teks yang akan publik (sama sifatnya dengan teks berlaku), jadi tidak bergantung pada data pasien.
pub(super) async fn upcoming(
    pool: &PgPool,
    clock: &dyn Clock,
    drafts: DraftPolicy,
) -> Result<ActiveConsentText, RequestError> {
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| RequestError::Unavailable)?;
    upcoming_text(
        &mut conn,
        ConsentType::PatientDataProcessing,
        clock.now(),
        drafts,
    )
    .await
    .map_err(text_error)?
    .ok_or(RequestError::NotFound)
}
