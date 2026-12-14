//! Handler daftar klinik penaung untuk pendaftaran tenaga kesehatan (`GET /practitioner/v1/clinics`, `openapi/nakes.json`,
//! US-202 AC4). Tanpa login (`PublicReason::PublicContent`), dengan batas laju konten publik per alamat IP.

use super::clinic_directory::{self, Clinic, ClinicSearchInput};
use super::error::CatalogError;
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess, ClientAddr};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use crate::rate_limit::Verdict;
use authz::PolicyRouter;
use axum::Extension;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::CorrelationId;
use observability::security;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::routes;

const ROUTE: &str = "/practitioner/v1/clinics";

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(policy::clinic_directory(), routes!(search_clinics))
}

/// Pencarian klinik penaung.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct ClinicSearchParams {
    /// Bagian nama klinik atau kota, 3-100 karakter (tanpa membedakan huruf besar/kecil).
    #[param(min_length = 3, max_length = 100)]
    q: String,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (UUID).
    #[param(
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    cursor: Option<String>,
    /// Jumlah item (1-50, bawaan 20).
    #[param(minimum = 1, maximum = 50)]
    limit: Option<i64>,
}

/// Satu klinik rekanan aktif yang dapat dipilih sebagai klinik penaung.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ClinicDto {
    /// ID klinik (`partner_id` di formulir pendaftaran).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    id: String,
    /// Nama tampilan klinik.
    #[schema(example = "Klinik Sehat Bersama")]
    display_name: String,
    /// Kota klinik.
    #[schema(example = "Jakarta Selatan")]
    city_name: String,
}

impl From<Clinic> for ClinicDto {
    fn from(c: Clinic) -> Self {
        Self {
            id: c.id.hyphenated().to_string(),
            display_name: c.display_name,
            city_name: c.city_name,
        }
    }
}

envelope_schema!(
    /// Respons satu halaman klinik penaung.
    ClinicPageEnvelope {
        page: ClinicDto,
        ClinicPageData
    }
);

fn fail(state: &AppState, cid: CorrelationId, e: CatalogError) -> Response {
    if let CatalogError::Internal(what) = &e {
        tracing::error!(error = *what, "clinic_directory_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

/// Cari klinik rekanan aktif untuk dipilih sebagai klinik penaung saat mendaftar (US-202 AC1, AC4). Klinik yang tidak
/// aktif, belum diverifikasi, atau terhapus tidak tampil. Hanya ID, nama, dan kota.
#[utoipa::path(
    get,
    path = "/practitioner/v1/clinics",
    tag = "registration",
    operation_id = "health_worker_clinic_search",
    params(ClinicSearchParams),
    responses(
        (status = 200, description = "Satu halaman klinik aktif, urut nama.", body = ClinicPageEnvelope, content_type = "application/json"),
        (status = 422, description = "Teks pencarian kurang dari 3 atau lebih dari 100 karakter, cursor, atau jumlah item tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas laju per alamat IP terlampaui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn search_clinics(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    addr: ClientAddr,
    params: Result<Query<ClinicSearchParams>, QueryRejection>,
) -> Response {
    match state.public_content_limit().check(addr.0) {
        Verdict::Allowed => {}
        Verdict::Limited { first } => {
            if first {
                security::rate_limited(None, ROUTE);
            }
            return fail(&state, cid, CatalogError::RateLimited);
        }
    }
    let r = async {
        let Query(p) = params.map_err(|_| {
            CatalogError::Validation(vec![FieldError::new(
                "$query",
                "invalid_format",
                "Parameter tidak valid",
            )])
        })?;
        clinic_directory::search_clinics(
            state.pool(),
            &ClinicSearchInput {
                q: Some(p.q.as_str()),
                cursor: p.cursor.as_deref(),
                limit: p.limit,
            },
        )
        .await
    }
    .await;
    match r {
        Ok((items, meta)) => {
            let items: Vec<ClinicDto> = items.into_iter().map(Into::into).collect();
            ApiSuccess(Success::page(items, meta).with_correlation_id(cid)).into_response()
        }
        Err(e) => fail(&state, cid, e),
    }
}
