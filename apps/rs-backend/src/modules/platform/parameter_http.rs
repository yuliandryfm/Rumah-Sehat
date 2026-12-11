//! Handler dan DTO Back Office parameter bisnis (US-812 AC1-AC3; PB-01-PB-10, PB-15-PB-20). Hanya Super Admin
//! (`policy::business_parameters`); sub-peran lain `403`, realm lain `401`. Permintaan menolak field tidak dikenal;
//! satuan ditentukan sistem per parameter, bukan isian. Respons `no-store` (pengaturan operasional).

use super::error::ParameterError;
use super::parameter::{DEFINITIONS, ParameterUnit, validate_change};
use super::parameter_repo::HISTORY_ROWS;
use super::parameter_service::{
    self as service, ListedParameter, ParameterSaved, REASON_MAX_CHARS, RowState,
};
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PolicyRouter, Principal};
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

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(
            policy::business_parameters(),
            routes!(list_parameters, set_parameter),
        )
        .routes(policy::business_parameters(), routes!(cancel_parameter))
}

// ---------------------------------------------------------------- DTO

/// Satuan nilai (DD A6.3 `unit`), ditentukan sistem per parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ParameterUnitDto {
    /// Menit.
    Minute,
    /// Jam.
    Hour,
    /// Hari kalender.
    Day,
    /// Hari kerja (kalender hari kerja Super Admin).
    Workday,
    /// Jumlah.
    Count,
}

impl ParameterUnitDto {
    const fn from_unit(u: ParameterUnit) -> Self {
        match u {
            ParameterUnit::Minute => Self::Minute,
            ParameterUnit::Hour => Self::Hour,
            ParameterUnit::Day => Self::Day,
            ParameterUnit::Workday => Self::Workday,
            ParameterUnit::Count => Self::Count,
        }
    }
}

/// Satu nilai parameter (berlaku, mendatang, atau riwayat).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ParameterValueDto {
    business_parameter_id: String,
    /// Nilai positif dalam satuan parameter.
    value: i64,
    #[schema(format = DateTime)]
    effective_from: String,
}

impl ParameterValueDto {
    fn from_listed(p: &ListedParameter) -> Result<Self, time::error::Format> {
        Ok(Self {
            business_parameter_id: p.id.hyphenated().to_string(),
            value: p.value,
            effective_from: p.effective_from.format(&Rfc3339)?,
        })
    }
}

/// Satu parameter dan lingkup beserta nilainya (US-812 AC1 "tersimpan dengan riwayat").
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct BusinessParameterDto {
    /// Kode parameter: `pb_01`-`pb_10`, `pb_15`-`pb_20` (PRD §3.7).
    #[schema(example = "pb_01")]
    param_code: String,
    /// Lingkup; kosong bila parameter tanpa lingkup. PB-01: `consultation`, `clinic_registration`, `lab_registration`,
    /// `home_visit`; PB-08: `reminder_1`, `reminder_2`.
    scope_key: String,
    unit: ParameterUnitDto,
    /// Nilai yang berlaku sekarang; `null` bila belum ada (pemakai gagal tertutup).
    #[schema(required)]
    current: Option<ParameterValueDto>,
    /// Nilai mendatang, waktu berlaku terdekat dulu.
    scheduled: Vec<ParameterValueDto>,
    /// Nilai yang sudah tergantikan, terbaru dulu (paling banyak 10; riwayat lengkap di audit trail E-14).
    history: Vec<ParameterValueDto>,
}

/// Nilai baru satu parameter (US-812 AC1).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct BusinessParameterRequest {
    #[schema(example = "pb_02", max_length = 8)]
    param_code: String,
    /// Kosong atau tidak diisi untuk parameter tanpa lingkup.
    #[serde(default)]
    #[schema(example = "", max_length = 32)]
    scope_key: String,
    /// Bilangan bulat lebih dari nol dalam satuan parameter (US-812 AC3).
    #[serde(default)]
    #[schema(minimum = 1, maximum = 2_147_483_647_i64)]
    value: Option<i64>,
    /// Kosong = berlaku segera; diisi wajib setelah sekarang, dengan offset zona waktu (RFC 3339).
    #[serde(default)]
    #[schema(format = DateTime)]
    effective_from: Option<String>,
}

/// Pembatalan nilai mendatang.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct BusinessParameterCancelRequest {
    /// Alasan pembatalan (1-500 karakter).
    #[schema(min_length = 1, max_length = 500)]
    reason: String,
}

/// Nilai yang baru disimpan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct BusinessParameterSavedDto {
    business_parameter_id: String,
    #[schema(format = DateTime)]
    effective_from: String,
}

impl BusinessParameterSavedDto {
    fn from_saved(s: ParameterSaved) -> Result<Self, time::error::Format> {
        Ok(Self {
            business_parameter_id: s.id.hyphenated().to_string(),
            effective_from: s.effective_from.format(&Rfc3339)?,
        })
    }
}

/// Hasil pembatalan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct BusinessParameterCancelledDto {
    cancelled: bool,
}

envelope_schema!(
    /// Respons daftar parameter bisnis.
    BusinessParameterListEnvelope {
        items: BusinessParameterDto,
        BusinessParameterList
    }
);
envelope_schema!(
    /// Respons nilai parameter yang baru disimpan.
    BusinessParameterSavedEnvelope {
        data: BusinessParameterSavedDto,
        created
    }
);
envelope_schema!(
    /// Respons pembatalan nilai mendatang.
    BusinessParameterCancelledEnvelope {
        data: BusinessParameterCancelledDto
    }
);

/// Mengelompokkan baris per definisi (urut [`DEFINITIONS`]); parameter tanpa baris tetap muncul dengan `current` kosong.
fn group(rows: &[ListedParameter]) -> Result<Vec<BusinessParameterDto>, time::error::Format> {
    let mut out = Vec::new();
    for d in DEFINITIONS {
        for scope in d.scopes {
            let mine: Vec<&ListedParameter> = rows
                .iter()
                .filter(|r| r.key.code() == d.code && r.key.scope() == *scope)
                .collect();
            let pick = |s: RowState| -> Result<Vec<ParameterValueDto>, time::error::Format> {
                mine.iter()
                    .filter(|r| r.state == s)
                    .map(|r| ParameterValueDto::from_listed(r))
                    .collect()
            };
            let mut scheduled = pick(RowState::Scheduled)?;
            scheduled.reverse();
            let mut history = pick(RowState::Superseded)?;
            history.truncate(usize::try_from(HISTORY_ROWS).unwrap_or(0));
            out.push(BusinessParameterDto {
                param_code: d.code.to_string(),
                scope_key: (*scope).to_string(),
                unit: ParameterUnitDto::from_unit(d.unit),
                current: pick(RowState::Current)?.into_iter().next(),
                scheduled,
                history,
            });
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- pembantu

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: ParameterError) -> Response {
    if let ParameterError::Internal(what) = &e {
        tracing::error!(error = *what, "business_parameter_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn body_error(e: &JsonRejection) -> ParameterError {
    match e {
        e if crate::http_support::json_body_too_large(e) => ParameterError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => ParameterError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => ParameterError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => ParameterError::BadRequest,
    }
}

fn dto_error(_: time::error::Format) -> ParameterError {
    ParameterError::Internal("timestamp_format")
}

/// Waktu mulai berlaku: kosong = segera; diisi wajib RFC 3339 (dengan offset) dan setelah sekarang.
pub(super) fn effective_from_input(
    raw: Option<&str>,
    now: OffsetDateTime,
) -> Result<Option<OffsetDateTime>, ParameterError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let t = OffsetDateTime::parse(raw, &Rfc3339).map_err(|_| {
        ParameterError::Validation(vec![FieldError::new(
            "effective_from",
            "invalid_format",
            "Tanggal mulai berlaku tidak valid",
        )])
    })?;
    if t <= now {
        return Err(ParameterError::Validation(vec![FieldError::new(
            "effective_from",
            "not_in_future",
            "Tanggal mulai berlaku tidak boleh lampau. Kosongkan untuk berlaku segera",
        )]));
    }
    Ok(Some(t))
}

/// Alasan pembatalan: dipangkas, 1-500 karakter.
pub(super) fn reason_input(raw: &str) -> Result<String, ParameterError> {
    let t = raw.trim();
    if t.is_empty() || t.chars().count() > REASON_MAX_CHARS {
        return Err(ParameterError::Validation(vec![FieldError::new(
            "reason",
            "invalid_length",
            "Isi alasan 1 sampai 500 karakter",
        )]));
    }
    Ok(t.to_string())
}

const READ_401: &str = "Belum login, token tidak sah, atau akun nonaktif.";

// ---------------------------------------------------------------- handler

/// Parameter bisnis PB-01-PB-10 dan PB-15-PB-20 dengan nilai berlaku, mendatang, dan riwayat terbaru (US-812 AC1).
#[utoipa::path(
    get,
    path = "/backoffice/v1/business-parameters",
    tag = "business-parameter",
    operation_id = "business_parameters_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Parameter dan nilainya.", body = BusinessParameterListEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_parameters(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = async {
        let rows = service::list(state.pool(), &principal).await?;
        group(&rows).map_err(dto_error)
    }
    .await;
    match r {
        Ok(items) => {
            no_store(ApiSuccess(Success::list(items).with_correlation_id(cid)).into_response())
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Menyimpan nilai baru satu parameter, berlaku segera atau tanggal mendatang (US-812 AC1); E-14 dengan nilai lama dan
/// baru. Pesanan yang pembayarannya dibuat sebelum waktu berlaku memakai nilai lama (AC2, AB-17).
#[utoipa::path(
    post,
    path = "/backoffice/v1/business-parameters",
    tag = "business-parameter",
    operation_id = "business_parameter_set",
    security(("bearer" = [])),
    request_body(content = BusinessParameterRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Nilai tersimpan.", body = BusinessParameterSavedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: waktu berlaku bentrok dengan nilai lain untuk parameter dan lingkup yang sama.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "1004: Content-Type bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: isian tidak valid (parameter atau lingkup tidak dikenal, nilai kosong, nol, atau negatif, tanggal lampau).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn set_parameter(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<BusinessParameterRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let (key, value) = validate_change(req.param_code.trim(), req.scope_key.trim(), req.value)
            .map_err(ParameterError::Validation)?;
        let from = effective_from_input(req.effective_from.as_deref(), state.clock().now())?;
        let s = service::set(state.pool(), state.clock(), &principal, key, value, from).await?;
        BusinessParameterSavedDto::from_saved(s).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Membatalkan nilai mendatang yang belum berlaku (hapus lunak dengan alasan, DD §0.8 butir 2); E-14. Nilai yang sudah
/// berlaku tidak dapat dibatalkan (AB-17); gantikan dengan nilai baru.
#[utoipa::path(
    post,
    path = "/backoffice/v1/business-parameters/{business_parameter_id}/cancel",
    tag = "business-parameter",
    operation_id = "business_parameter_cancel",
    security(("bearer" = [])),
    params(("business_parameter_id" = String, Path, description = "ID nilai parameter (UUID).")),
    request_body(content = BusinessParameterCancelRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Nilai mendatang dibatalkan.", body = BusinessParameterCancelledEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: nilai tidak ada atau sudah dibatalkan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: nilai sudah berlaku sehingga tidak dapat dibatalkan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "1004: Content-Type bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: alasan kosong atau lebih dari 500 karakter.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn cancel_parameter(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<BusinessParameterCancelRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| ParameterError::NotFound)?;
        let reason = reason_input(&req.reason)?;
        service::cancel(state.pool(), state.clock(), &principal, id, reason).await
    }
    .await;
    match r {
        Ok(()) => no_store(
            ApiSuccess(
                Success::ok(BusinessParameterCancelledDto { cancelled: true })
                    .with_correlation_id(cid),
            )
            .into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::platform::parameter::ParameterKey;

    // trace: US-812 AC1 (berlaku segera atau tanggal mendatang, tanpa tanggal lampau)
    #[test]
    fn effective_from_is_now_or_future_only() {
        let now = time::macros::datetime!(2026-12-10 05:00 UTC);
        assert!(effective_from_input(None, now).unwrap().is_none());
        assert!(effective_from_input(Some("  "), now).unwrap().is_none());
        assert!(
            effective_from_input(Some("2026-12-11T00:00:00+07:00"), now)
                .unwrap()
                .is_some()
        );
        for bad in [
            "2026-12-10T05:00:00Z",
            "2020-01-01T00:00:00Z",
            "2026-12-11",
            "2026-12-11T08:00",
        ] {
            assert!(matches!(
                effective_from_input(Some(bad), now),
                Err(ParameterError::Validation(_))
            ));
        }
    }

    #[test]
    fn reason_is_trimmed_and_bounded() {
        assert_eq!(reason_input("  salah ketik ").unwrap(), "salah ketik");
        assert!(reason_input("   ").is_err());
        assert!(reason_input(&"x".repeat(501)).is_err());
        assert!(reason_input(&"x".repeat(500)).is_ok());
    }

    // trace: US-812 AC1 (riwayat), fail-closed tanpa nilai berlaku
    #[test]
    fn grouping_lists_every_definition_with_its_rows() {
        let t = |s: &str| OffsetDateTime::parse(s, &Rfc3339).unwrap();
        let row = |code: &str, scope: &str, v: i64, at: &str, state: RowState| ListedParameter {
            id: foundation::new_id(),
            key: ParameterKey::new(code, scope).unwrap(),
            value: v,
            effective_from: t(at),
            state,
        };
        // Urutan masukan sama dengan repo: waktu berlaku terbaru dulu.
        let rows = vec![
            row("pb_02", "", 30, "2027-03-01T00:00:00Z", RowState::Scheduled),
            row("pb_02", "", 20, "2027-02-01T00:00:00Z", RowState::Scheduled),
            row("pb_02", "", 15, "2026-12-01T00:00:00Z", RowState::Current),
            row(
                "pb_02",
                "",
                10,
                "2026-11-01T00:00:00Z",
                RowState::Superseded,
            ),
        ];
        let out = group(&rows).unwrap();
        assert_eq!(
            out.len(),
            20,
            "16 parameter, PB-01 empat lingkup, PB-08 dua lingkup"
        );
        let pb02 = out.iter().find(|p| p.param_code == "pb_02").unwrap();
        assert_eq!(pb02.unit, ParameterUnitDto::Minute);
        assert_eq!(pb02.current.as_ref().unwrap().value, 15);
        let next: Vec<i64> = pb02.scheduled.iter().map(|v| v.value).collect();
        assert_eq!(next, [20, 30]);
        assert_eq!(pb02.history.len(), 1);
        let pb01 = out
            .iter()
            .filter(|p| p.param_code == "pb_01")
            .map(|p| p.scope_key.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            pb01,
            [
                "consultation",
                "clinic_registration",
                "lab_registration",
                "home_visit"
            ]
        );
        assert!(
            out.iter()
                .filter(|p| p.param_code != "pb_02")
                .all(|p| p.current.is_none())
        );
    }
}
