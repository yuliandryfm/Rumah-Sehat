//! Pembatasan layanan berdasarkan status verifikasi identitas (US-107, BR-003, BR-004, BR-008, AB-01).
//!
//! Konsultasi online, home visit, serta pendaftaran klinik dan lab hanya dapat dipesan untuk penerima layanan
//! (pemilik akun atau anggota keluarga) yang identitasnya berstatus "Disetujui" (AB-01, US-107 AC1, AC3).
//! Pembelian produk tidak mewajibkan identitas (AB-01, US-107 AC2), jadi modul produk tidak memanggil gerbang ini.
//!
//! Modul ini pemilik status identitas; modul pemesanan tidak membaca tabel `profile` langsung (aturan pemilik
//! tabel arch-check) dan memakai dua pintu di `api`:
//! - [`eligibility`]: relasi kepemilikan (KU-03: milik akun lain = 404 identik dengan tidak ada) lalu status,
//!   untuk endpoint aplikasi pasien sebelum memulai pemesanan dan untuk pemeriksaan awal modul pemesanan;
//! - [`eligibility_in_tx`]: di transaksi pemesanan milik pemanggil dengan bukti `authz::OwnedCareRecipient`,
//!   mengunci baris penerima layanan (`FOR SHARE`) supaya penurunan status yang bersamaan (ubah nama atau tanggal
//!   lahir, US-105 AC3; pengajuan dokumen baru, AB-05a a) menunggu transaksi pemesanan selesai atau sebaliknya.
//!
//! Langkah berikutnya ([`ServiceNextStep`]) berupa kode, bukan teks: aplikasi memilih pesan dan tautannya
//! (US-107 AC1). Data diri pendaftaran yang belum dikonfirmasi menghalangi pengajuan identitas (`3206`, US-101 AC1d,
//! KEPUTUSAN-536), jadi langkahnya `confirm_profile` lebih dulu.

use super::domain::{IdentityStatus, VerificationStatus};
use super::error::ProfileError;
use super::repo::{self, EligibilityRow};
use super::service::owned_recipient;
use authz::{OwnedCareRecipient, Principal, Sensitivity};
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};

/// Langkah berikutnya bagi pasien sebelum layanan berverifikasi dapat dipesan (US-107 AC1, AC3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceNextStep {
    /// Identitas disetujui: pemesanan berlanjut ke pemilihan jadwal (US-107 AC3).
    ChooseSchedule,
    /// Data diri pendaftaran belum dikonfirmasi; pengajuan identitas ditolak `3206` sampai dikonfirmasi
    /// (US-101 AC1d, KEPUTUSAN-536).
    ConfirmProfile,
    /// "Belum diunggah": unggah NIK dan foto dokumen identitas (US-106).
    UploadIdentity,
    /// "Menunggu verifikasi": tunggu keputusan Verifikator (US-201), termasuk setelah perubahan nama atau tanggal
    /// lahir (US-105 AC3).
    WaitForReview,
    /// "Ditolak": ajukan ulang dokumen identitas (AB-05, US-106 AC1).
    ResubmitIdentity,
}

impl ServiceNextStep {
    /// Kode API (snake_case).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ChooseSchedule => "choose_schedule",
            Self::ConfirmProfile => "confirm_profile",
            Self::UploadIdentity => "upload_identity",
            Self::WaitForReview => "wait_for_review",
            Self::ResubmitIdentity => "resubmit_identity",
        }
    }
}

/// Hasil pemeriksaan gerbang layanan berverifikasi untuk satu penerima layanan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceEligibility {
    /// Penerima layanan yang diperiksa.
    pub care_recipient_id: Uuid,
    /// `not_uploaded` | `pending` | `approved` | `rejected` (AB-05).
    pub identity_status: &'static str,
    /// Layanan berverifikasi boleh dipesan (hanya bila identitas "Disetujui", AB-01).
    pub can_book: bool,
    /// Langkah berikutnya; `ChooseSchedule` bila dan hanya bila `can_book`.
    pub next_step: ServiceNextStep,
}

/// Aturan murni US-107: hanya "Disetujui" yang boleh dipesan; langkah berikutnya dari status tampilan dan
/// konfirmasi data diri.
fn decide(status: IdentityStatus, profile_confirmed: bool) -> (bool, ServiceNextStep) {
    match status {
        IdentityStatus::Approved => (true, ServiceNextStep::ChooseSchedule),
        IdentityStatus::Pending => (false, ServiceNextStep::WaitForReview),
        IdentityStatus::NotUploaded | IdentityStatus::Rejected if !profile_confirmed => {
            (false, ServiceNextStep::ConfirmProfile)
        }
        IdentityStatus::NotUploaded => (false, ServiceNextStep::UploadIdentity),
        IdentityStatus::Rejected => (false, ServiceNextStep::ResubmitIdentity),
    }
}

fn from_row(
    care_recipient_id: Uuid,
    row: EligibilityRow,
) -> Result<ServiceEligibility, ProfileError> {
    let effective = row
        .status
        .as_deref()
        .map(|c| VerificationStatus::parse(c).ok_or(ProfileError::Internal("corrupt_row")))
        .transpose()?;
    let status = IdentityStatus::from_effective(effective)
        .ok_or(ProfileError::Internal("cancelled_effective_request"))?;
    let (can_book, next_step) = decide(status, row.profile_confirmed);
    Ok(ServiceEligibility {
        care_recipient_id,
        identity_status: status.as_str(),
        can_book,
        next_step,
    })
}

/// Pemeriksaan untuk pemanggil pasien: relasi kepemilikan lebih dulu (ID tidak ada dan milik akun lain = `NotFound`
/// yang sama, KU-03), lalu status. Tanpa aksi sensitif dan tanpa audit (PRD US-107).
pub(super) async fn eligibility(
    pool: &PgPool,
    principal: &Principal,
    route: &str,
    care_recipient_id: Uuid,
) -> Result<ServiceEligibility, ProfileError> {
    owned_recipient(
        pool,
        principal,
        route,
        care_recipient_id,
        Sensitivity::NonSensitive,
    )
    .await?;
    let row = repo::service_eligibility(pool, care_recipient_id)
        .await?
        .ok_or(ProfileError::NotFound)?;
    from_row(care_recipient_id, row)
}

/// Pemeriksaan di transaksi pemesanan milik pemanggil (bukti relasi sudah ada), dengan kunci baris penerima layanan
/// sampai transaksi itu selesai.
pub(super) async fn eligibility_in_tx(
    conn: &mut PgConnection,
    recipient: &OwnedCareRecipient,
) -> Result<ServiceEligibility, ProfileError> {
    let id = recipient.care_recipient_id();
    let row = repo::service_eligibility_locked(conn, id)
        .await?
        .ok_or(ProfileError::NotFound)?;
    from_row(id, row)
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-107 AC1, AC3, AB-01 (hanya "Disetujui" boleh dipesan; langkah berikutnya per status)
    #[test]
    fn only_approved_identity_may_book() {
        let cases = [
            (IdentityStatus::Approved, true, true, "choose_schedule"),
            (IdentityStatus::Approved, false, true, "choose_schedule"),
            (IdentityStatus::Pending, true, false, "wait_for_review"),
            (IdentityStatus::Pending, false, false, "wait_for_review"),
            (IdentityStatus::NotUploaded, true, false, "upload_identity"),
            (IdentityStatus::NotUploaded, false, false, "confirm_profile"),
            (IdentityStatus::Rejected, true, false, "resubmit_identity"),
            (IdentityStatus::Rejected, false, false, "confirm_profile"),
        ];
        for (status, confirmed, can_book, step) in cases {
            let (b, s) = decide(status, confirmed);
            assert_eq!((b, s.as_str()), (can_book, step), "{status:?} {confirmed}");
            assert_eq!(b, s == ServiceNextStep::ChooseSchedule);
        }
    }
}
