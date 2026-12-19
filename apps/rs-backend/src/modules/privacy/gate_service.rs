//! Gerbang persetujuan untuk pemesanan baru (T1 persetujuan EP-16), dipakai modul pemesanan lewat `privacy::api`, dan
//! untuk pembuatan percobaan pembayaran pesanan pasien oleh modul `payment` (TD-739).
//!
//! - US-1601 AC2 dan US-1603 AC6 (TD-708): akun berstatus "Persetujuan ditarik" (`consent_withdrawn`) atau
//!   "Pemrosesan dibatasi" (`restricted`) tidak dapat memesan layanan baru. Status dibaca lewat `profile::api`.
//! - US-104 AC4, AC5 (TD-736): setelah tanggal berlaku versi teks baru, pasien wajib menyetujui versi itu sebelum
//!   dapat memesan. "Disetujui" = setiap butir wajib versi `patient_data_processing` yang berlaku menurut jam
//!   aplikasi punya bukti terakhir `granted` di tingkat pasien (aturan sama dengan `GET /patient/v1/consent-status`,
//!   [`super::repo::missing_required_grants`]). Butir opsional tidak menentukan. Versi berlaku tidak ada (atau draf di
//!   production, KEPUTUSAN-289) = gagal-tertutup `Unavailable`.
//! - Status pemrosesan diperiksa lebih dulu: butir utama yang ditarik juga membuat versi berlaku "belum disetujui",
//!   tetapi pasien perlu pesan yang tepat.
//! - [`booking_consent_gate_in_tx`] mengambil kunci advisory persetujuan per pasien yang sama dengan persetujuan ulang
//!   dan penarikan (`grant_repo::lock_patient_consent`), sehingga penarikan atau persetujuan ulang yang bersamaan
//!   berjalan berurutan dengan transaksi pemesanan: pesanan yang lolos gerbang sudah tersimpan sebelum penarikan
//!   dibaca (lalu terlihat sebagai pesanan terdampak, US-1601 AC3), atau pemesanan melihat status sesudah penarikan.
//!   Penulis status pemrosesan lain (pembatasan oleh Petugas PDP, US-1603 AC6, belum dibangun) wajib mengambil kunci
//!   yang sama.
//!
//! Hanya baca; tidak menulis bukti dan tidak mencatat audit. Tidak mencatat ID pasien di application log.

use super::domain::ConsentType;
use super::error::PrivacyError;
use super::grant_repo;
use super::repo;
use super::service::{DraftPolicy, active_text};
use crate::modules::profile::api::{self as profile, ProcessingStatus, ProcessingStatusError};
use foundation::{Clock, Uuid};
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Keputusan gerbang persetujuan untuk pemesanan baru.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookingConsent {
    /// Boleh memesan: status pemrosesan normal dan versi teks berlaku sudah disetujui.
    Allowed,
    /// Akun berstatus "Persetujuan ditarik" (US-1601 AC2).
    ConsentWithdrawn,
    /// Akun berstatus "Pemrosesan dibatasi" (US-1603 AC6).
    ProcessingRestricted,
    /// Butir wajib versi teks berlaku belum disetujui (US-104 AC4, AC5).
    CurrentVersionNotAccepted,
}

impl BookingConsent {
    /// `true` hanya untuk [`BookingConsent::Allowed`].
    pub fn allowed(self) -> bool {
        self == Self::Allowed
    }
}

fn status_error(e: ProcessingStatusError) -> PrivacyError {
    match e {
        ProcessingStatusError::Database => PrivacyError::Unavailable,
        ProcessingStatusError::NotFound => PrivacyError::Internal("patient_missing"),
        ProcessingStatusError::Corrupt => PrivacyError::Internal("processing_status_corrupt"),
    }
}

async fn evaluate(
    conn: &mut PgConnection,
    patient_id: Uuid,
    now: OffsetDateTime,
    drafts: DraftPolicy,
) -> Result<BookingConsent, PrivacyError> {
    let status = profile::processing_status(&mut *conn, patient_id)
        .await
        .map_err(status_error)?
        .ok_or(PrivacyError::Internal("patient_missing"))?;
    match status {
        ProcessingStatus::ConsentWithdrawn => return Ok(BookingConsent::ConsentWithdrawn),
        ProcessingStatus::Restricted => return Ok(BookingConsent::ProcessingRestricted),
        ProcessingStatus::Normal => {}
    }
    let current = active_text(&mut *conn, ConsentType::PatientDataProcessing, now, drafts)
        .await?
        .ok_or_else(|| {
            tracing::error!("consent_text_missing");
            PrivacyError::Unavailable
        })?;
    let missing = repo::missing_required_grants(&mut *conn, current.version_id, patient_id)
        .await
        .map_err(|_| PrivacyError::Unavailable)?;
    Ok(if missing == 0 {
        BookingConsent::Allowed
    } else {
        BookingConsent::CurrentVersionNotAccepted
    })
}

/// Pemeriksaan awal (tanpa kunci) sebelum pemesanan memanggil pihak ketiga: pasien `patient_id` pada jam `clock`.
pub async fn booking_consent_gate(
    pool: &PgPool,
    clock: &dyn Clock,
    drafts: DraftPolicy,
    patient_id: Uuid,
) -> Result<BookingConsent, PrivacyError> {
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| PrivacyError::Unavailable)?;
    evaluate(&mut conn, patient_id, clock.now(), drafts).await
}

/// Pemeriksaan ulang di transaksi pemesanan pemanggil, sesudah kunci advisory persetujuan per pasien (dilepas saat
/// transaksi selesai). Selain `Allowed` wajib menghentikan pemesanan tanpa efek.
pub async fn booking_consent_gate_in_tx(
    conn: &mut PgConnection,
    patient_id: Uuid,
    now: OffsetDateTime,
    drafts: DraftPolicy,
) -> Result<BookingConsent, PrivacyError> {
    grant_repo::lock_patient_consent(&mut *conn, patient_id)
        .await
        .map_err(|_| PrivacyError::Unavailable)?;
    evaluate(conn, patient_id, now, drafts).await
}
