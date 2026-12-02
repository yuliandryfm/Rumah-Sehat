//! DTO endpoint kesehatan. Isinya sengaja minimal dan tanpa data pribadi, versi, atau nama
//! dependensi (docs/05-stack.md §7: endpoint kesehatan dibaca pemeriksa luar).

use crate::openapi::envelope_schema;
use serde::Serialize;
use utoipa::ToSchema;

/// Status kesehatan.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum HealthStatus {
    /// Proses sehat atau siap.
    Ok,
}

/// Isi `data` respons kesehatan.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub(super) struct HealthData {
    pub(super) status: HealthStatus,
}

envelope_schema!(
    /// Bentuk dokumentasi respons sukses kesehatan (ADR-034 butir 1). Dipakai hanya untuk skema
    /// OpenAPI; isi sebenarnya dibangun `envelope::Success`. Test `tests/openapi_schema_drift.rs`
    /// menjaga keduanya tetap sama.
    HealthEnvelope { data: HealthData }
);
