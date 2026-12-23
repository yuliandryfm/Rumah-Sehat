//! Status pemrosesan data pasien (`app.patient.processing_status`, DD A2.1): `normal`, `consent_withdrawn`
//! ("Persetujuan ditarik", US-1601 AC2), `restricted` ("Pemrosesan dibatasi", US-1603 AC6). Kolom milik modul
//! `profile`; modul lain mengubah dan membacanya hanya lewat `profile::api` (coding-standards §1.3).
//!
//! Perubahan ditulis di transaksi pemanggil (modul `privacy`, yang juga menulis bukti persetujuan dan event E-13 di
//! transaksi yang sama). Baris pasien dikunci `FOR UPDATE` sebelum dibaca, sehingga dua perubahan paralel berjalan
//! berurutan. `processing_status_changed_at` = jam aplikasi pemanggil (batas efek 3 x 24 jam diukur dari kolom ini,
//! UP-54).

use super::processing_repo;
use foundation::Uuid;
use sqlx::PgConnection;
use time::OffsetDateTime;

/// Status pemrosesan data pasien.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessingStatus {
    /// Pemrosesan berjalan normal.
    Normal,
    /// Butir persetujuan utama ditarik (US-1601 AC2).
    ConsentWithdrawn,
    /// Pemrosesan dibatasi Petugas PDP (US-1603 AC6).
    Restricted,
}

impl ProcessingStatus {
    /// Nilai kolom (CHECK `ck_patient_processing_status`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::ConsentWithdrawn => "consent_withdrawn",
            Self::Restricted => "restricted",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "normal" => Some(Self::Normal),
            "consent_withdrawn" => Some(Self::ConsentWithdrawn),
            "restricted" => Some(Self::Restricted),
            _ => None,
        }
    }
}

/// Status sebelum dan sesudah satu permintaan perubahan. `before == after` berarti tidak ada yang ditulis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessingStatusChange {
    /// Status sebelum.
    pub before: ProcessingStatus,
    /// Status sesudah.
    pub after: ProcessingStatus,
}

impl ProcessingStatusChange {
    /// `true` bila status berubah (baris pasien ditulis).
    pub fn changed(&self) -> bool {
        self.before != self.after
    }
}

/// Galat perubahan status: pasien tidak ada/terhapus, nilai kolom tak dikenal, atau galat database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessingStatusError {
    /// Pasien tidak ada atau terhapus (ADR-003).
    NotFound,
    /// Nilai kolom di luar CHECK (anomali data).
    Corrupt,
    /// Galat database.
    Database,
}

/// Status tujuan bila butir utama ditarik: `normal` menjadi `consent_withdrawn`; `restricted` tetap (pembatasan
/// oleh Petugas PDP tidak ditimpa penarikan; pencabutannya nanti membaca bukti persetujuan, US-1603 AC6);
/// `consent_withdrawn` tetap.
fn after_primary_withdrawn(before: ProcessingStatus) -> ProcessingStatus {
    match before {
        ProcessingStatus::Normal => ProcessingStatus::ConsentWithdrawn,
        other => other,
    }
}

/// Status tujuan bila butir utama disetujui kembali (US-1601 AC2 "memberi persetujuan kembali"): `consent_withdrawn`
/// menjadi `normal`; `restricted` tetap (hanya Petugas PDP yang mencabut pembatasan, US-1603 AC6); `normal` tetap.
fn after_primary_regranted(before: ProcessingStatus) -> ProcessingStatus {
    match before {
        ProcessingStatus::ConsentWithdrawn => ProcessingStatus::Normal,
        other => other,
    }
}

async fn transition(
    conn: &mut PgConnection,
    patient_id: Uuid,
    actor_account_id: Uuid,
    now: OffsetDateTime,
    rule: fn(ProcessingStatus) -> ProcessingStatus,
) -> Result<ProcessingStatusChange, ProcessingStatusError> {
    let raw = processing_repo::lock_status(&mut *conn, patient_id)
        .await
        .map_err(|_| ProcessingStatusError::Database)?
        .ok_or(ProcessingStatusError::NotFound)?;
    let before = ProcessingStatus::parse(&raw).ok_or(ProcessingStatusError::Corrupt)?;
    let after = rule(before);
    if after != before {
        processing_repo::write_status(
            &mut *conn,
            patient_id,
            after.as_str(),
            actor_account_id,
            now,
        )
        .await
        .map_err(|_| ProcessingStatusError::Database)?;
    }
    Ok(ProcessingStatusChange { before, after })
}

/// Butir persetujuan utama pasien `patient_id` disetujui kembali oleh akun `actor_account_id`: status
/// `consent_withdrawn` menjadi `normal` di transaksi pemanggil; status lain tidak diubah.
pub async fn mark_primary_consent_regranted(
    conn: &mut PgConnection,
    patient_id: Uuid,
    actor_account_id: Uuid,
    now: OffsetDateTime,
) -> Result<ProcessingStatusChange, ProcessingStatusError> {
    transition(
        conn,
        patient_id,
        actor_account_id,
        now,
        after_primary_regranted,
    )
    .await
}

/// Status tujuan saat Petugas PDP menerapkan pembatasan (US-1603 AC6): status apa pun menjadi `restricted`, termasuk
/// `consent_withdrawn` (pembatasan lebih kuat dan baru berakhir lewat pencabutan oleh Petugas PDP).
fn after_restriction_applied(_: ProcessingStatus) -> ProcessingStatus {
    ProcessingStatus::Restricted
}

/// Status tujuan saat Petugas PDP mencabut pembatasan (US-1603 AC6): `restricted` kembali ke status menurut bukti
/// persetujuan (`consent_withdrawn` bila bukti butir utama terakhir adalah penarikan, selain itu `normal`); status lain
/// tidak diubah.
fn after_restriction_lifted(before: ProcessingStatus, primary_withdrawn: bool) -> ProcessingStatus {
    match before {
        ProcessingStatus::Restricted if primary_withdrawn => ProcessingStatus::ConsentWithdrawn,
        ProcessingStatus::Restricted => ProcessingStatus::Normal,
        other => other,
    }
}

/// Petugas PDP `actor_account_id` menerapkan "Pemrosesan dibatasi" pada pasien `patient_id` (US-1603 AC6) di
/// transaksi pemanggil. Pasien yang sudah dibatasi tidak ditulis ulang (`changed() == false`).
pub async fn mark_processing_restricted(
    conn: &mut PgConnection,
    patient_id: Uuid,
    actor_account_id: Uuid,
    now: OffsetDateTime,
) -> Result<ProcessingStatusChange, ProcessingStatusError> {
    transition(
        conn,
        patient_id,
        actor_account_id,
        now,
        after_restriction_applied,
    )
    .await
}

/// Petugas PDP `actor_account_id` mencabut "Pemrosesan dibatasi" pasien `patient_id` (US-1603 AC6) di transaksi
/// pemanggil. `primary_withdrawn` = bukti butir persetujuan utama terakhir pasien adalah penarikan (dibaca pemanggil di
/// transaksi yang sama, di bawah kunci persetujuan pasien). Pasien yang tidak sedang dibatasi tidak diubah.
pub async fn lift_processing_restriction(
    conn: &mut PgConnection,
    patient_id: Uuid,
    actor_account_id: Uuid,
    now: OffsetDateTime,
    primary_withdrawn: bool,
) -> Result<ProcessingStatusChange, ProcessingStatusError> {
    let rule: fn(ProcessingStatus) -> ProcessingStatus = if primary_withdrawn {
        |b| after_restriction_lifted(b, true)
    } else {
        |b| after_restriction_lifted(b, false)
    };
    transition(conn, patient_id, actor_account_id, now, rule).await
}

/// Status pemrosesan pasien `patient_id` di koneksi pemanggil, tanpa kunci. `None` bila pasien tidak ada atau
/// terhapus. Untuk gerbang modul lain (mis. pemesanan baru ditolak saat "Persetujuan ditarik", US-1601 AC2).
pub async fn processing_status(
    conn: &mut PgConnection,
    patient_id: Uuid,
) -> Result<Option<ProcessingStatus>, ProcessingStatusError> {
    let s = processing_repo::status(&mut *conn, patient_id)
        .await
        .map_err(|_| ProcessingStatusError::Database)?;
    match s {
        None => Ok(None),
        Some(s) => ProcessingStatus::parse(&s)
            .map(Some)
            .ok_or(ProcessingStatusError::Corrupt),
    }
}

/// Status pemrosesan pasien akun `account_id` dengan baris `patient` dikunci `FOR SHARE` di transaksi pemanggil
/// (gerbang perubahan data di transaksi, TD-1160/TD-1161). `None` bila akun tanpa pasien atau pasiennya terhapus.
pub(super) async fn share_locked_processing_status(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<ProcessingStatus>, ProcessingStatusError> {
    let s = processing_repo::share_lock_status_of_account(&mut *conn, account_id)
        .await
        .map_err(|_| ProcessingStatusError::Database)?;
    match s {
        None => Ok(None),
        Some(s) => ProcessingStatus::parse(&s)
            .map(Some)
            .ok_or(ProcessingStatusError::Corrupt),
    }
}

/// Butir persetujuan utama pasien `patient_id` ditarik oleh akun `actor_account_id` (US-1601 AC2): status
/// `normal` menjadi `consent_withdrawn` di transaksi pemanggil; status lain tidak diubah.
pub async fn mark_primary_consent_withdrawn(
    conn: &mut PgConnection,
    patient_id: Uuid,
    actor_account_id: Uuid,
    now: OffsetDateTime,
) -> Result<ProcessingStatusChange, ProcessingStatusError> {
    transition(
        conn,
        patient_id,
        actor_account_id,
        now,
        after_primary_withdrawn,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-1601 AC2 (butir utama ditarik = "Persetujuan ditarik"), US-1603 AC6 (pembatasan tidak ditimpa)
    #[test]
    fn primary_withdrawal_moves_only_normal_accounts() {
        assert_eq!(
            after_primary_withdrawn(ProcessingStatus::Normal),
            ProcessingStatus::ConsentWithdrawn
        );
        assert_eq!(
            after_primary_withdrawn(ProcessingStatus::ConsentWithdrawn),
            ProcessingStatus::ConsentWithdrawn
        );
        assert_eq!(
            after_primary_withdrawn(ProcessingStatus::Restricted),
            ProcessingStatus::Restricted
        );
    }

    // trace: US-1601 AC2 (persetujuan kembali mengakhiri "Persetujuan ditarik"), US-1603 AC6
    #[test]
    fn primary_regrant_restores_only_withdrawn_accounts() {
        assert_eq!(
            after_primary_regranted(ProcessingStatus::ConsentWithdrawn),
            ProcessingStatus::Normal
        );
        assert_eq!(
            after_primary_regranted(ProcessingStatus::Normal),
            ProcessingStatus::Normal
        );
        assert_eq!(
            after_primary_regranted(ProcessingStatus::Restricted),
            ProcessingStatus::Restricted
        );
    }

    // trace: US-1603 AC6 (pembatasan menimpa status apa pun; pencabutan kembali ke status menurut bukti persetujuan)
    #[test]
    fn restriction_applies_to_any_status_and_lifting_restores_the_consent_based_status() {
        for s in [
            ProcessingStatus::Normal,
            ProcessingStatus::ConsentWithdrawn,
            ProcessingStatus::Restricted,
        ] {
            assert_eq!(after_restriction_applied(s), ProcessingStatus::Restricted);
        }
        assert_eq!(
            after_restriction_lifted(ProcessingStatus::Restricted, false),
            ProcessingStatus::Normal
        );
        assert_eq!(
            after_restriction_lifted(ProcessingStatus::Restricted, true),
            ProcessingStatus::ConsentWithdrawn
        );
        // Pencabutan tidak mengubah akun yang tidak sedang dibatasi.
        for w in [false, true] {
            assert_eq!(
                after_restriction_lifted(ProcessingStatus::Normal, w),
                ProcessingStatus::Normal
            );
            assert_eq!(
                after_restriction_lifted(ProcessingStatus::ConsentWithdrawn, w),
                ProcessingStatus::ConsentWithdrawn
            );
        }
    }

    // trace: DD A2.1 CHECK `ck_patient_processing_status`
    #[test]
    fn status_values_round_trip_and_unknown_is_rejected() {
        for s in [
            ProcessingStatus::Normal,
            ProcessingStatus::ConsentWithdrawn,
            ProcessingStatus::Restricted,
        ] {
            assert_eq!(ProcessingStatus::parse(s.as_str()), Some(s));
        }
        assert_eq!(ProcessingStatus::parse("frozen"), None);
    }
}
