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
