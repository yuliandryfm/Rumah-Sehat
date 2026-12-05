//! Dukungan modul `identity` untuk pemulihan akses HR korporat (A32-T13b, ADR-032 butir 7.3; modul pemilik alur:
//! `corporate`). Dua hal, keduanya di transaksi pemanggil dan tanpa panggilan Keycloak (KEPUTUSAN-125):
//!
//! - [`recovery_accounts`]: fakta akun (jenis, aktif, email, nama) yang dibutuhkan alur pemulihan, karena tabel
//!   `account` milik modul ini (arch-check). Email dan nama dibawa [`Sensitive`]; pemanggil menampilkan email
//!   tersamar saja ke staf (KEPUTUSAN-911).
//! - [`record_wa_reset_intent`]: niat `idp_provisioning_intent` operasi `reset_wa_factor` tujuan
//!   `hr_access_recovery` (realm `korporat`) beserta status `pending` dan job [`WA_RESET_JOB_TYPE`], dicatat di
//!   transaksi yang sama dengan transisi `executed` (KEPUTUSAN-908). Pelaksana job (panggilan Keycloak,
//!   pencabutan sesi SSO, `rs_wa_reset_pending`) adalah A32-T14 (KEPUTUSAN-907, TD-242). Sejak A32-T14 B5a jenis
//!   job ini masuk daftar tertutup `IdpJobKind` (amandemen ADR-030 2026-12-05) dengan prasyarat saja, tanpa panggilan
//!   tulis (KEPUTUSAN-1049). Flag `CORPORATE_RECOVERY_ENABLED` hanya boleh hidup bila [`wa_reset_handler_available`]
//!   benar (penjaga start worker, KEPUTUSAN-946), dan fungsi itu tetap `false` sampai pelaksana lengkap.

use super::idp_domain::{IntentRules, IntentStatus, PAYLOAD_INTENT_KEY};
use super::idp_repo::{IntentEventDetails, IntentStatusStore, map_db};
use super::idp_service::{IDP_JOB_DEDUPE_PURPOSE, IDP_JOB_MAX_ATTEMPTS, IntentActor, IntentError};
use foundation::{Clock, CorrelationId, Sensitive, Uuid, new_id};
use platform_jobs::{DedupeKey, JobPayload, JobType, MaxAttempts, NewJob, enqueue};
use sqlx::PgConnection;
use std::fmt;

/// Jenis job IdP pelaksana reset faktor WhatsApp (handler di A32-T14).
pub const WA_RESET_JOB_TYPE: &str = "idp_reset_wa_factor";
/// Nilai `idp_provisioning_intent.operation`.
pub const WA_RESET_OPERATION: &str = "reset_wa_factor";
/// Nilai `idp_provisioning_intent.purpose`.
pub const WA_RESET_PURPOSE: &str = "hr_access_recovery";

/// Benar bila worker IdP build ini menjalankan pemulihan lengkap. Dipakai penjaga start worker (flag hidup tanpa
/// pelaksana = gagal start, rancangan R2.9/R3.1, KEPUTUSAN-960). Sejak B5a [`super::idp_domain::IdpJobKind`] mengenal
/// [`WA_RESET_JOB_TYPE`], tetapi handlernya hanya memeriksa prasyarat; keberadaan jenis job tidak lagi berarti
/// pelaksana lengkap, jadi nilainya konstanta `false` sampai urutan tulis (B5b), reenroll (B6), dan pemberitahuan
/// dengan syarat email pemilik (B8a) masuk; diganti `recovery_handlers_available()` di B14 (rancangan A32-T14 §3.4).
pub const fn wa_reset_handler_available() -> bool {
    false
}

/// Fakta satu akun untuk alur pemulihan.
#[derive(Clone)]
pub struct RecoveryAccount {
    /// `account.id`.
    pub id: Uuid,
    /// `account.account_type` (`corporate_admin`, `rs_admin`, ...).
    pub account_type: String,
    /// `status = active`, belum terhapus, belum dianonimkan.
    pub active: bool,
    /// Email akun (salinan, KEPUTUSAN-45). Tidak pernah ke log, audit, atau respons utuh.
    pub email: Sensitive<String>,
    /// Nama akun bila ada (untuk identitas yang dilihat rekan, KEPUTUSAN-919).
    pub full_name: Option<Sensitive<String>>,
}

impl fmt::Debug for RecoveryAccount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RecoveryAccount")
            .field("id", &self.id)
            .field("account_type", &self.account_type)
            .field("active", &self.active)
            .finish_non_exhaustive()
    }
}

/// Galat baca akun (tanpa isi).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoveryAccountLookupFailed;

/// Fakta akun `ids` (urut ID). Akun yang tidak ada tidak dikembalikan.
pub async fn recovery_accounts(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<Vec<RecoveryAccount>, RecoveryAccountLookupFailed> {
    let rows = sqlx::query!(
        "SELECT id, account_type, email, full_name, \
                (status = 'active' AND deleted_at IS NULL AND anonymized_at IS NULL) AS \"active!\" \
           FROM app.account WHERE id = ANY($1::uuid[]) ORDER BY id",
        ids,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(|_| RecoveryAccountLookupFailed)?;
    Ok(rows
        .into_iter()
        .map(|r| RecoveryAccount {
            id: r.id,
            account_type: r.account_type,
            active: r.active,
            email: Sensitive::new(r.email),
            full_name: r.full_name.map(Sensitive::new),
        })
        .collect())
}

/// Mencatat niat reset faktor WhatsApp + status `pending` + job [`WA_RESET_JOB_TYPE`] di transaksi pemanggil
/// (KEPUTUSAN-908). Pelaku `system` (worker eksekusi). Mengembalikan ID niat; pemanggil (modul `corporate`) mencatat
/// tautan eksekusi dengan ID ini di transaksi yang sama (KEPUTUSAN-985). Handler worker IdP (rancangan A32-T14 §9
/// B5a) menolak niat tanpa tautan.
pub async fn record_wa_reset_intent(
    conn: &mut PgConnection,
    account_id: Uuid,
    correlation_id: CorrelationId,
    clock: &dyn Clock,
) -> Result<Uuid, IntentError> {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.idp_provisioning_intent \
             (id, created_at, created_by, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) \
         VALUES ($1, $2, NULL, $3, 'korporat', $4, $5, NULL, $6)",
        id,
        clock.now(),
        account_id,
        WA_RESET_OPERATION,
        WA_RESET_PURPOSE,
        correlation_id.as_uuid(),
    )
    .execute(&mut *conn)
    .await
    .map_err(|e| IntentError::Repo(map_db(e)))?;
    let actor = IntentActor::SYSTEM;
    let mut store = IntentStatusStore {
        conn: &mut *conn,
        intent_id: id,
        details: IntentEventDetails {
            event_id: new_id(),
            reason_code: None,
            actor_type: actor.actor_type,
            actor_account_id: actor.account_id,
            correlation_id: correlation_id.as_uuid(),
        },
    };
    status_flow::transition(&mut store, &IntentRules, IntentStatus::Pending)
        .await
        .map_err(|e| match e {
            status_flow::TransitionError::Store(r) => IntentError::Repo(r),
            _ => IntentError::InvalidIntent,
        })?;
    let job = NewJob::new(
        JobType::new(WA_RESET_JOB_TYPE).map_err(|_| IntentError::Queue)?,
        JobPayload::new()
            .with_id(PAYLOAD_INTENT_KEY, id)
            .map_err(|_| IntentError::Queue)?,
        clock.now(),
        MaxAttempts::new(IDP_JOB_MAX_ATTEMPTS).map_err(|_| IntentError::Queue)?,
    )
    .dedupe_key(DedupeKey::for_entity(IDP_JOB_DEDUPE_PURPOSE, id).map_err(|_| IntentError::Queue)?);
    enqueue(&mut *conn, &job)
        .await
        .map_err(|_| IntentError::Queue)?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::identity::idp_domain::{IdpJobKind, IntentPurpose};

    // trace: KEPUTUSAN-960, -1049 (NEGATIF): jenis job reset dikenal worker IdP sejak B5a, tetapi penjaga start tetap
    // menolak flag pemulihan karena pelaksana belum lengkap.
    #[test]
    fn wa_reset_job_is_known_but_the_start_guard_stays_closed() {
        assert!(WA_RESET_JOB_TYPE.starts_with(IdpJobKind::JOB_TYPE_PREFIX));
        assert_eq!(
            IdpJobKind::from_job_type(WA_RESET_JOB_TYPE),
            Some(IdpJobKind::ResetWaFactor)
        );
        assert_eq!(IdpJobKind::ResetWaFactor.operation(), WA_RESET_OPERATION);
        assert_eq!(IntentPurpose::HrAccessRecovery.as_str(), WA_RESET_PURPOSE);
        assert!(!wa_reset_handler_available());
    }
}
