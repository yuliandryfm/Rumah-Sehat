//! Aktivasi pertama akun tenaga kesehatan (US-202 B2, TD-715; pola aktivasi pasien F1-T50 dan HR TD-192).
//!
//! Login pertama yang berhasil di realm `nakes` berarti tautan aktivasi sudah dijalankan: email terverifikasi
//! (`VERIFY_EMAIL`), password dibuat (`UPDATE_PASSWORD`), dan nomor WhatsApp terbukti (`rs-wa-enroll`); alur
//! `rs-browser-mfa` realm `nakes` mewajibkan password lalu kode WhatsApp atau kode pemulihan (KEPUTUSAN-1741). Pengambil
//! event Keycloak (`jobs.rs`) memanggil [`activate_on_first_login`] di transaksi teraudit event E-01 itu, sehingga
//! perubahan status akun, tanda terima event, dan E-10 ter-commit atau batal bersama.
//!
//! Aktivasi hanya membuka akses ke endpoint terautentikasi `/practitioner/v1` (status akun `active`, KU-10). Status
//! verifikasi profil (`health_worker.verification_status`) tidak disentuh: tenaga kesehatan "Menunggu verifikasi" atau
//! "Ditolak" tetap hanya dapat melihat status dan melengkapi dokumen (US-202 AC2) sampai Verifikator memutuskan (US-203).

use super::admin_service::ActivationError;
use crate::modules::practitioner::api as practitioner;
use audit::{
    Actor, AuditContext, AuditEvent, Code, EventCode, FieldChange, FieldRule, ObjectPolicy,
    ObjectRef, Outcome,
};
use foundation::Uuid;
use sqlx::PgConnection;

/// Aksi E-10 aktivasi pertama akun tenaga kesehatan.
pub(super) const ACTIVATE_ACTION: &str = "health_worker_account_activated";

/// Kebijakan audit objek akun untuk aktivasi (E-10): hanya status, tanpa email, nama, atau nomor WhatsApp.
static HEALTH_WORKER_ACCOUNT_POLICY: ObjectPolicy =
    ObjectPolicy::non_clinical("account", &[FieldRule::value("status")]);

/// `pending_activation` → `active` untuk akun `health_worker` realm `nakes` yang belum dihapus, pada `at` (waktu event
/// Keycloak). `Ok(None)` bila akun bukan tenaga kesehatan yang menunggu aktivasi (login kedua, akun nonaktif, akun
/// realm lain). E-10 [`ACTIVATE_ACTION`]: aktor = tenaga kesehatan itu, objek = akunnya, `tenant` = klinik penaung
/// profilnya (pola E-10 pendaftaran, KEPUTUSAN-1757), konteks = sumber event login (IP menurut Keycloak).
pub(super) async fn activate_on_first_login(
    conn: &mut PgConnection,
    account_id: Uuid,
    context: &AuditContext,
    at: time::OffsetDateTime,
) -> Result<Option<AuditEvent>, ActivationError> {
    let done = sqlx::query!(
        "UPDATE app.account SET status = 'active', status_changed_at = $2, updated_at = $2 \
          WHERE id = $1 AND account_type = 'health_worker' AND idp_realm = 'nakes' \
            AND status = 'pending_activation' AND deleted_at IS NULL",
        account_id,
        at,
    )
    .execute(&mut *conn)
    .await
    .map_err(ActivationError::Db)?;
    if done.rows_affected() != 1 {
        return Ok(None);
    }
    // Galat database di sini membatalkan transaksi seperti event yang tidak dapat disusun (pengambil event mengulang
    // putaran); modul `practitioner` tidak meneruskan galat sqlx.
    let clinic = practitioner::clinic_of_account(conn, account_id)
        .await
        .map_err(|_| ActivationError::Audit)?;
    let build = || -> Result<AuditEvent, audit::AuditError> {
        let status = |v: &str| audit::Value::code(v);
        let event = AuditEvent::new(
            EventCode::E10,
            Code::new(ACTIVATE_ACTION)?,
            Actor::account(account_id, Code::new("health_worker")?, Vec::new()),
            ObjectRef::with_uuid(&HEALTH_WORKER_ACCOUNT_POLICY, account_id),
        )
        .outcome(Outcome::success())
        .context(context)
        .change(FieldChange::new(
            "status",
            Some(status("pending_activation")?),
            Some(status("active")?),
        ));
        Ok(match clinic {
            Some(partner_id) => event.tenant(partner_id),
            None => event,
        })
    };
    build().map(Some).map_err(|_| ActivationError::Audit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_policy_and_codes_are_valid() {
        assert!(HEALTH_WORKER_ACCOUNT_POLICY.validate().is_ok());
        for c in [ACTIVATE_ACTION, "health_worker"] {
            assert!(Code::new(c).is_ok(), "{c}");
        }
    }
}
