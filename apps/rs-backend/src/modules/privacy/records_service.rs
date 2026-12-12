//! Use case daftar persetujuan milik pasien (`GET /patient/v1/consents`; US-1601 AC1, bukti US-104 AC2; T1 EP-16).
//!
//! Hanya baca: status terkini setiap butir yang pernah disetujui atau ditarik pasien akun pemanggil (versi, butir,
//! waktu, kanal). Subjek diambil dari token (akun pemanggil), tanpa ID di path atau query, sehingga data pasien lain
//! tidak dapat diminta (KU-03). Akun tanpa data pasien = `404`. Tidak mencatat audit: membaca bukti persetujuan
//! sendiri bukan aksi sensitif di katalog E-01..E-18 (sama dengan daftar permintaan hak subjek data milik sendiri).
//!
//! Tidak pernah mencatat ID pasien, ID butir, atau isi label di application log.

use super::error::RequestError;
use super::repo::{self, PatientConsentRow};
use crate::modules::profile::api::{self as profile, ProfileError};
use authz::{AccountType, Principal};
use foundation::Uuid;
use sqlx::PgPool;
use time::OffsetDateTime;

/// Batas atas baris yang dikembalikan. Jumlah butir per versi kecil (butir tetap per versi teks, US-104 AC3), jadi
/// batas ini hanya pengaman; melampauinya adalah anomali data dan dijawab `500` (bukan dipotong diam-diam, karena
/// daftar yang terpotong menyembunyikan bukti persetujuan dari pemiliknya).
pub(super) const MAX_CONSENT_ROWS: i64 = 200;

/// Status terkini satu butir.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ConsentStatus {
    /// Bukti terakhir `granted`.
    Granted,
    /// Bukti terakhir `withdrawn`.
    Withdrawn,
}

/// Kanal bukti terakhir (DD A3.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ConsentChannel {
    /// Aplikasi pasien.
    PatientApp,
    /// Dicatat lewat backoffice.
    Backoffice,
}

/// Satu butir persetujuan beserta status terkininya.
#[derive(Debug, Clone)]
pub(super) struct ConsentRecordView {
    pub(super) consent_item_id: Uuid,
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) item_code: String,
    pub(super) label: String,
    pub(super) is_primary: bool,
    pub(super) is_required: bool,
    pub(super) consent_text_version_id: Uuid,
    pub(super) consent_type: String,
    pub(super) version_label: String,
    pub(super) effective_from: OffsetDateTime,
    pub(super) status: ConsentStatus,
    pub(super) channel: ConsentChannel,
    pub(super) recorded_at: OffsetDateTime,
}

fn status_of(action: &str) -> Result<ConsentStatus, RequestError> {
    match action {
        "granted" => Ok(ConsentStatus::Granted),
        "withdrawn" => Ok(ConsentStatus::Withdrawn),
        _ => Err(RequestError::Internal("corrupt_row")),
    }
}

fn channel_of(channel: &str) -> Result<ConsentChannel, RequestError> {
    match channel {
        "patient_app" => Ok(ConsentChannel::PatientApp),
        "backoffice" => Ok(ConsentChannel::Backoffice),
        // `corporate_portal` hanya untuk baris akun HR (CHECK `ck_consent_record_channel_subject`), tidak mungkin
        // muncul di baris pasien.
        _ => Err(RequestError::Internal("corrupt_row")),
    }
}

fn view(r: PatientConsentRow) -> Result<ConsentRecordView, RequestError> {
    Ok(ConsentRecordView {
        status: status_of(&r.action)?,
        channel: channel_of(&r.channel)?,
        consent_item_id: r.consent_item_id,
        care_recipient_id: r.care_recipient_id,
        item_code: r.item_code,
        label: r.label,
        is_primary: r.is_primary,
        is_required: r.is_required,
        consent_text_version_id: r.consent_text_version_id,
        consent_type: r.consent_type,
        version_label: r.version_label,
        effective_from: r.effective_from,
        recorded_at: r.recorded_at,
    })
}

/// Persetujuan milik pasien akun pemanggil (US-1601 AC1). Akun bukan pasien atau tanpa data pasien = `404`.
pub(super) async fn own_consents(
    pool: &PgPool,
    principal: &Principal,
) -> Result<Vec<ConsentRecordView>, RequestError> {
    if principal.account_type() != AccountType::Patient {
        return Err(RequestError::NotFound);
    }
    let patient_id = profile::patient_id_of_account(pool, principal.account_id())
        .await
        .map_err(|e| match e {
            ProfileError::Database => RequestError::Unavailable,
            _ => RequestError::Internal("profile_lookup"),
        })?
        .ok_or(RequestError::NotFound)?;
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| RequestError::Unavailable)?;
    let rows = repo::latest_patient_records(&mut conn, patient_id, MAX_CONSENT_ROWS + 1)
        .await
        .map_err(|_| RequestError::Unavailable)?;
    if i64::try_from(rows.len()).unwrap_or(i64::MAX) > MAX_CONSENT_ROWS {
        tracing::error!("consent_list_over_limit");
        return Err(RequestError::Internal("consent_list_over_limit"));
    }
    drop(conn);
    // Pertahanan berlapis (KU-03): database tidak memaksakan `care_recipient` milik pasien yang sama dengan
    // `consent_record.patient_id`, jadi baris yang menunjuk penerima layanan milik akun lain (atau yang sudah
    // terhapus, ADR-003) tidak ditampilkan. Kepemilikan dibaca lewat api.rs modul profile (§1.3).
    let mut owned: std::collections::HashMap<Uuid, bool> = std::collections::HashMap::new();
    let mut visible = Vec::with_capacity(rows.len());
    for row in rows {
        if let Some(care_recipient_id) = row.care_recipient_id {
            let is_own = match owned.get(&care_recipient_id) {
                Some(known) => *known,
                None => {
                    let owner = profile::care_recipient_owner(pool, care_recipient_id)
                        .await
                        .map_err(|e| match e {
                            ProfileError::Database => RequestError::Unavailable,
                            _ => RequestError::Internal("care_recipient_owner"),
                        })?;
                    let own = owner.is_some_and(|o| o.account_id() == principal.account_id());
                    owned.insert(care_recipient_id, own);
                    own
                }
            };
            if !is_own {
                continue;
            }
        }
        visible.push(row);
    }
    visible.into_iter().map(view).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-1601 AC1 (status terkini butir), DD A3.3 (nilai action dan channel)
    #[test]
    fn maps_known_values_and_rejects_unknown() {
        assert_eq!(status_of("granted").ok(), Some(ConsentStatus::Granted));
        assert_eq!(status_of("withdrawn").ok(), Some(ConsentStatus::Withdrawn));
        assert!(matches!(
            status_of("revoked"),
            Err(RequestError::Internal("corrupt_row"))
        ));
        assert_eq!(
            channel_of("patient_app").ok(),
            Some(ConsentChannel::PatientApp)
        );
        assert_eq!(
            channel_of("backoffice").ok(),
            Some(ConsentChannel::Backoffice)
        );
        assert!(matches!(
            channel_of("corporate_portal"),
            Err(RequestError::Internal("corrupt_row"))
        ));
    }
}
