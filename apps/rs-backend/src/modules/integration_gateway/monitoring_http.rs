//! Handler Back Office pemantauan integrasi rekanan (US-1405 AC1-AC3, D-C09; [`super::monitoring`]). Semua rute hanya
//! Super Admin atau Verifikator (KEPUTUSAN-2042); sub-peran lain `403` (tercatat middleware), realm lain `401`. Respons
//! `no-store`. Tanpa audit baca: isinya data badan usaha, waktu, dan hitungan galat tanpa data pribadi (pola daftar
//! antrean, KEPUTUSAN-1439).

use super::health_repo::{ErrorRow, HealthRow};
use super::monitoring::{
    self, IntegrationStatus, MonitorDetail, MonitorRow, MonitorView, MonitoringError,
};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{AdminSubRole, Policy, PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, Path, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use utoipa_axum::routes;

/// Kebijakan rute pemantauan: Super Admin atau Verifikator (KEPUTUSAN-2042), aplikasi Portal Rekanan (CR-063).
fn policy() -> Policy {
    Policy::rs_admin(&[AdminSubRole::SuperAdmin, AdminSubRole::Verifier])
}

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy(), routes!(list_integrations))
        .routes(policy(), routes!(integration_detail))
        .routes(policy(), routes!(change_integration_status))
}

/// Status integrasi rekanan (DD A5.1, US-1405 AC1): Belum, Uji, Aktif, Terganggu, Nonaktif.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PartnerIntegrationStatusDto {
    /// Belum.
    NotStarted,
    /// Uji.
    Testing,
    /// Aktif.
    Active,
    /// Terganggu (hanya ditetapkan sistem).
    Disrupted,
    /// Nonaktif.
    Inactive,
}

impl From<IntegrationStatus> for PartnerIntegrationStatusDto {
    fn from(s: IntegrationStatus) -> Self {
        match s {
            IntegrationStatus::NotStarted => Self::NotStarted,
            IntegrationStatus::Testing => Self::Testing,
            IntegrationStatus::Active => Self::Active,
            IntegrationStatus::Disrupted => Self::Disrupted,
            IntegrationStatus::Inactive => Self::Inactive,
        }
    }
}

impl From<PartnerIntegrationStatusDto> for IntegrationStatus {
    fn from(s: PartnerIntegrationStatusDto) -> Self {
        match s {
            PartnerIntegrationStatusDto::NotStarted => Self::NotStarted,
            PartnerIntegrationStatusDto::Testing => Self::Testing,
            PartnerIntegrationStatusDto::Active => Self::Active,
            PartnerIntegrationStatusDto::Disrupted => Self::Disrupted,
            PartnerIntegrationStatusDto::Inactive => Self::Inactive,
        }
    }
}

/// Satu rekanan di pemantauan integrasi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerIntegrationSummaryDto {
    partner_id: String,
    display_name: String,
    legal_name: String,
    /// `clinic`, `lab`, `beauty_store`, `medical_device_store`, atau `pharmacy` (DD A5.1).
    partner_type: String,
    city_name: String,
    /// `own_system` (sistem sendiri) atau `rme_minimal` (RME minimalis, AB-64).
    system_source: String,
    /// Status siklus hidup rekanan: `pending_verification`, `active`, `inactive`, atau `rejected` (DD A5.1).
    lifecycle_status: String,
    integration_status: PartnerIntegrationStatusDto,
    /// Waktu status integrasi terakhir berubah.
    #[schema(format = DateTime)]
    status_changed_at: String,
    /// Waktu sinkron terakhir yang berhasil (presisi satu menit); `null` bila belum pernah.
    #[schema(format = DateTime, required)]
    last_success_at: Option<String>,
    /// Waktu galat terakhir; `null` bila belum pernah.
    #[schema(format = DateTime, required)]
    last_failure_at: Option<String>,
    /// Awal rentetan gagal tanpa satu pun sinkron berhasil; `null` bila tidak sedang gagal.
    #[schema(format = DateTime, required)]
    failing_since: Option<String>,
    /// Jumlah galat integrasi masuk dan keluar dalam 24 jam terakhir.
    error_count_24h: i64,
}

/// Jumlah klinik dan lab terintegrasi (KPI-03, KPI-04; US-1405 AC3, AB-64).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct IntegratedPartnerCountsDto {
    /// KPI-03: klinik Aktif berstatus integrasi Aktif, termasuk pengguna RME minimalis.
    clinics: i64,
    /// KPI-04: lab Aktif berstatus integrasi Aktif, termasuk pengguna RME minimalis.
    labs: i64,
}

/// Layar pemantauan integrasi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerIntegrationOverviewDto {
    /// Waktu server saat data dibaca (acuan "24 jam terakhir").
    #[schema(format = DateTime)]
    as_of: String,
    /// Batas tanpa sinkron berhasil sebelum Aktif menjadi Terganggu (menit).
    disrupted_after_minutes: i64,
    integrated: IntegratedPartnerCountsDto,
    /// Semua rekanan, nama tampil lalu ID.
    partners: Vec<PartnerIntegrationSummaryDto>,
}

/// Satu galat integrasi (tanpa isi pesan dan tanpa data pribadi, DD A18.4).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerIntegrationErrorDto {
    #[schema(format = DateTime)]
    occurred_at: String,
    /// `inbound` (pesan dari rekanan), `outbound_webhook` (pesan ke rekanan), atau `outbound_sync_check` (pemeriksaan
    /// ketersediaan sinkron).
    direction: String,
    /// Jenis pesan, mis. `slot_changes` atau `order_paid`.
    message_type: String,
    /// Kode respons ADR-034 empat digit.
    error_code: String,
    #[schema(required)]
    http_status: Option<i16>,
}

/// Detail pemantauan satu rekanan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerIntegrationDetailDto {
    #[schema(format = DateTime)]
    as_of: String,
    disrupted_after_minutes: i64,
    partner: PartnerIntegrationSummaryDto,
    /// Alasan perubahan status terakhir oleh admin; `null` bila diubah sistem atau belum pernah diubah admin.
    #[schema(required)]
    status_reason: Option<String>,
    /// Status yang dapat dipilih admin sekarang (Uji, Aktif, Nonaktif selain status sekarang).
    allowed_statuses: Vec<PartnerIntegrationStatusDto>,
    /// Paling banyak 20 galat terbaru, terbaru dulu.
    recent_errors: Vec<PartnerIntegrationErrorDto>,
}

/// Ubah status integrasi rekanan.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PartnerIntegrationStatusRequest {
    /// Status baru: `testing`, `active`, atau `inactive`.
    status: PartnerIntegrationStatusDto,
    /// Status yang dilihat admin saat memutuskan; berbeda dengan status sekarang = `409 3005` tanpa efek.
    expected_status: PartnerIntegrationStatusDto,
    /// Alasan 1-500 karakter (dipangkas).
    #[schema(max_length = 2000)]
    reason: String,
}

envelope_schema!(
    /// Layar pemantauan integrasi rekanan.
    PartnerIntegrationOverviewEnvelope {
        data: PartnerIntegrationOverviewDto
    }
);
envelope_schema!(
    /// Detail pemantauan integrasi satu rekanan.
    PartnerIntegrationDetailEnvelope {
        data: PartnerIntegrationDetailDto
    }
);

fn ts(t: OffsetDateTime) -> Result<String, MonitoringError> {
    t.format(&Rfc3339)
        .map_err(|_| MonitoringError::Internal("timestamp_format"))
}

fn ts_opt(t: Option<OffsetDateTime>) -> Result<Option<String>, MonitoringError> {
    t.map(ts).transpose()
}

fn summary(r: MonitorRow) -> Result<PartnerIntegrationSummaryDto, MonitoringError> {
    let h: Option<HealthRow> = r.health;
    Ok(PartnerIntegrationSummaryDto {
        partner_id: r.partner.id.hyphenated().to_string(),
        display_name: r.partner.display_name,
        legal_name: r.partner.legal_name,
        partner_type: r.partner.partner_type,
        city_name: r.partner.city_name,
        system_source: r.partner.system_source,
        lifecycle_status: r.partner.lifecycle_status,
        integration_status: r.status.into(),
        status_changed_at: ts(r.partner.integration_status_changed_at)?,
        last_success_at: ts_opt(h.and_then(|h| h.last_success_at))?,
        last_failure_at: ts_opt(h.and_then(|h| h.last_failure_at))?,
        failing_since: ts_opt(h.and_then(|h| h.failing_since))?,
        error_count_24h: r.errors_24h,
    })
}

fn overview(v: MonitorView) -> Result<PartnerIntegrationOverviewDto, MonitoringError> {
    Ok(PartnerIntegrationOverviewDto {
        as_of: ts(v.as_of)?,
        disrupted_after_minutes: monitoring::DISRUPTED_AFTER.whole_minutes(),
        integrated: IntegratedPartnerCountsDto {
            clinics: v.integrated.clinics,
            labs: v.integrated.labs,
        },
        partners: v.rows.into_iter().map(summary).collect::<Result<_, _>>()?,
    })
}

fn error_dto(e: ErrorRow) -> Result<PartnerIntegrationErrorDto, MonitoringError> {
    Ok(PartnerIntegrationErrorDto {
        occurred_at: ts(e.created_at)?,
        direction: e.direction,
        message_type: e.message_type,
        error_code: e.error_code,
        http_status: e.http_status,
    })
}

fn detail_dto(d: MonitorDetail) -> Result<PartnerIntegrationDetailDto, MonitoringError> {
    let allowed = d
        .row
        .status
        .admin_targets()
        .into_iter()
        .map(PartnerIntegrationStatusDto::from)
        .collect();
    let reason = d.row.partner.integration_status_reason.clone();
    Ok(PartnerIntegrationDetailDto {
        as_of: ts(d.as_of)?,
        disrupted_after_minutes: monitoring::DISRUPTED_AFTER.whole_minutes(),
        status_reason: reason,
        allowed_statuses: allowed,
        partner: summary(d.row)?,
        recent_errors: d
            .recent_errors
            .into_iter()
            .map(error_dto)
            .collect::<Result<_, _>>()?,
    })
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: MonitoringError) -> Response {
    if let MonitoringError::Internal(what) = &e {
        tracing::error!(error = *what, "partner_integration_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn ok<T: Serialize>(cid: CorrelationId, d: T) -> Response {
    no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response())
}

/// Galat pembacaan badan JSON. Teks galat serde tidak diteruskan (dapat memuat nilai masukan).
fn body_error(e: &JsonRejection) -> MonitoringError {
    match e {
        e if crate::http_support::json_body_too_large(e) => MonitoringError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => MonitoringError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => MonitoringError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => MonitoringError::BadRequest,
    }
}

/// ID di path yang bukan UUID = rekanan tidak ada (404).
fn path_id(raw: &str) -> Result<Uuid, MonitoringError> {
    Uuid::parse_str(raw).map_err(|_| MonitoringError::NotFound)
}

const AUTH_401: &str = "Belum login, token tidak sah, atau akun nonaktif.";
const ROLE_403: &str =
    "Bukan Super Admin atau Verifikator, atau tanpa akses aplikasi Portal Rekanan.";

/// Pemantauan integrasi semua rekanan (US-1405 AC1, AC3): status integrasi, sinkron terakhir berhasil, jumlah galat 24
/// jam terakhir, dan jumlah klinik/lab terintegrasi (KPI-03/KPI-04).
#[utoipa::path(
    get,
    path = "/backoffice/v1/partner-integrations",
    tag = "partner-integrations",
    operation_id = "partner_integration_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Pemantauan integrasi.", body = PartnerIntegrationOverviewEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_integrations(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = async {
        let v = monitoring::list(state.pool(), state.clock(), &principal).await?;
        overview(v)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Detail pemantauan integrasi satu rekanan: status beserta alasan terakhir, status yang dapat dipilih, dan 20 galat
/// terbaru (tanpa isi pesan).
#[utoipa::path(
    get,
    path = "/backoffice/v1/partner-integrations/{partner_id}",
    tag = "partner-integrations",
    operation_id = "partner_integration_detail",
    security(("bearer" = [])),
    params(("partner_id" = String, Path, description = "ID rekanan (UUID).")),
    responses(
        (status = 200, description = "Detail pemantauan.", body = PartnerIntegrationDetailEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn integration_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let d = monitoring::detail(state.pool(), state.clock(), &principal, id).await?;
        detail_dto(d)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengubah status integrasi rekanan menjadi Uji, Aktif, atau Nonaktif dengan alasan (US-1405 AC1, US-1402 AC2).
/// Terganggu hanya ditetapkan sistem (AC2). Dicatat E-10 tanpa teks alasan. Membalas detail terbaru.
#[utoipa::path(
    put,
    path = "/backoffice/v1/partner-integrations/{partner_id}/status",
    tag = "partner-integrations",
    operation_id = "partner_integration_status_change",
    security(("bearer" = [])),
    params(("partner_id" = String, Path, description = "ID rekanan (UUID).")),
    request_body(content = PartnerIntegrationStatusRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Status tersimpan; detail terbaru.", body = PartnerIntegrationDetailEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: status integrasi sudah berubah sejak dilihat, atau status yang sama dipilih.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid: status selain Uji/Aktif/Nonaktif (`not_allowed`), alasan kosong (`required`), lebih dari 500 karakter (`too_long`), atau berkarakter kendali (`invalid_format`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn change_integration_status(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<PartnerIntegrationStatusRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = path_id(&raw)?;
        let input =
            monitoring::status_input(req.status.into(), req.expected_status.into(), &req.reason)?;
        let d =
            monitoring::change_status(state.pool(), state.clock(), &principal, id, input).await?;
        detail_dto(d)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}
