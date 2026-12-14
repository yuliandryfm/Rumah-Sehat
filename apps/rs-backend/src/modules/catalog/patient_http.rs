//! Handler pencarian klinik dan lab untuk aplikasi pasien (`/patient/v1/partners`, realm `pasien`, US-401). Penegakan
//! token, status akun, dan sesi oleh middleware `authz`; handler hanya mengurai query/path, memanggil satu fungsi
//! use case, dan memetakan hasil ke envelope ADR-034.

use super::error::CatalogError;
use super::patient_catalog::{self, SearchInput};
use super::patient_dto::{
    PartnerSearchParams, PatientPartnerDto, PatientPartnerEnvelope, PatientPartnerPageEnvelope,
};
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::ErrorEnvelope;
use authz::PolicyRouter;
use axum::Extension;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::patient_catalog(), routes!(search_partners))
        .routes(policy::patient_catalog(), routes!(partner_detail))
}

const READ_401: &str = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.";

fn fail(state: &AppState, cid: CorrelationId, e: CatalogError) -> Response {
    if let CatalogError::Internal(what) = &e {
        tracing::error!(error = *what, "catalog_request_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

fn query_error() -> CatalogError {
    CatalogError::Validation(vec![FieldError::new(
        "$query",
        "invalid_format",
        "Parameter tidak valid",
    )])
}

/// Cari klinik dan lab rekanan yang aktif dan terintegrasi beserta layanannya, berdasarkan jenis, kota, dan nama
/// layanan (US-401 AC1, AC3). Lokasi perangkat tidak diperlukan. Harga dan jadwal belum termasuk (sumbernya belum
/// tersedia).
#[utoipa::path(
    get,
    path = "/patient/v1/partners",
    tag = "partner-catalog",
    operation_id = "patient_partner_search",
    security(("bearer" = [])),
    params(PartnerSearchParams),
    responses(
        (status = 200, description = "Satu halaman klinik dan lab, urut nama.", body = PatientPartnerPageEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (jenis, teks pencarian, cursor, atau jumlah item).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn search_partners(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    params: Result<Query<PartnerSearchParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(p) = params.map_err(|_| query_error())?;
        patient_catalog::search_partners(
            state.pool(),
            &SearchInput {
                partner_type: p.partner_type.map(Into::into),
                city: p.city.as_deref(),
                service: p.q.as_deref(),
                cursor: p.cursor.as_deref(),
                limit: p.limit,
            },
        )
        .await
    }
    .await;
    match r {
        Ok((items, meta)) => {
            let items: Vec<PatientPartnerDto> = items.into_iter().map(Into::into).collect();
            ApiSuccess(Success::page(items, meta).with_correlation_id(cid)).into_response()
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Detail satu klinik atau lab beserta semua layanannya (US-401 AC1). Rekanan yang tidak ada, nonaktif, atau belum
/// terintegrasi dijawab 404 yang sama.
#[utoipa::path(
    get,
    path = "/patient/v1/partners/{partner_id}",
    tag = "partner-catalog",
    operation_id = "patient_partner_get",
    security(("bearer" = [])),
    params(("partner_id" = String, Path, description = "ID rekanan (UUID).")),
    responses(
        (status = 200, description = "Detail klinik atau lab.", body = PatientPartnerEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan tidak ada, nonaktif, atau belum terintegrasi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn partner_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CatalogError::NotFound)?;
        patient_catalog::partner_detail(state.pool(), id).await
    }
    .await;
    match r {
        Ok(p) => ApiSuccess(Success::ok(PatientPartnerDto::from(p)).with_correlation_id(cid))
            .into_response(),
        Err(e) => fail(&state, cid, e),
    }
}
