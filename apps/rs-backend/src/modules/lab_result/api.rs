//! Antarmuka publik modul `lab_result` untuk modul lain dan perakitan aplikasi (coding-standards §1.3).

pub use super::domain::{
    LabTest, MAX_TESTS, normalize_correction_reason, normalize_tests, valid_external_result_id,
};
pub use super::error::{LabResultError, ReceiveError};
pub use super::receive::{
    PartnerLabResult, PlannedLabResult, PreparedLabResult, RecordedLabResult, RecordedTarget,
    ResultTarget, plan_partner_result, record_partner_result_in_tx, seal_partner_result,
};
