//! Antarmuka publik modul `lab_result` untuk modul lain dan perakitan aplikasi (coding-standards §1.3).

pub use super::domain::{
    LabTest, MAX_TESTS, normalize_correction_reason, normalize_tests, valid_external_result_id,
};
pub use super::error::{LabResultError, ReceiveError};
pub use super::receive::{
    PartnerLabResult, PlannedLabResult, PreparedLabResult, RecordedLabResult, RecordedTarget,
    ResultTarget, plan_partner_result, record_partner_result_in_tx, seal_partner_result,
};
/// Pemberitahuan saat hasil peserta korporat yang ditahan dirilis, dipanggil pencatat kehadiran (TD-2701).
pub use super::release::{ReleaseNoticeError, notify_released_corporate_results_in_tx};

/// TD-1641: penerima layanan pasien `patient_id` yang punya minimal satu hasil lab (sumber sama dengan daftar hasil lab
/// US-902: pendaftaran lab pasien itu yang sudah punya hasil). Pemanggil wajib sudah memastikan `patient_id` adalah
/// pasien akun pemanggil. Tidak menulis apa pun.
pub async fn care_recipients_with_results(
    pool: &sqlx::PgPool,
    patient_id: foundation::Uuid,
) -> Result<Vec<foundation::Uuid>, LabResultError> {
    let regs = crate::modules::ordering::api::lab_registrations_of_patient(pool, patient_id)
        .await
        .map_err(|e| match e {
            crate::modules::ordering::api::LabLinkError::Unavailable => LabResultError::Unavailable,
            crate::modules::ordering::api::LabLinkError::Internal => {
                LabResultError::Internal("lab_registration")
            }
        })?;
    if regs.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<foundation::Uuid> = regs.iter().map(|r| r.order_id).collect();
    let with_results = super::repo::orders_with_results(pool, &ids)
        .await
        .map_err(|e| match e {
            super::repo::RepoError::Unavailable => LabResultError::Unavailable,
            super::repo::RepoError::Other => LabResultError::Internal("lab_result_repo"),
        })?;
    let mut recipients: Vec<foundation::Uuid> = regs
        .into_iter()
        .filter(|r| with_results.contains(&r.order_id))
        .map(|r| r.care_recipient_id)
        .collect();
    recipients.sort_unstable();
    recipients.dedup();
    Ok(recipients)
}
