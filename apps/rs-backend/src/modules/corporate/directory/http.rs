//! Handler daftar perusahaan Verifikator (US-1916 K1): `GET /backoffice/v1/corporate-client-summaries`, kebijakan
//! `policy::verifier()` (realm `admin`, sub-peran Verifikator; sub-peran lain `403`, token realm lain termasuk HR
//! `korporat` `401`, oleh middleware). Handler hanya mengurai parameter, memanggil satu fungsi `service`, dan memetakan
//! hasil ke envelope ADR-034. Respons `no-store`.

use super::dto::{
    CorporateClientSummaryDto, CorporateClientSummaryListEnvelope, CorporateClientSummaryParams,
};
use super::service;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::domain::QueueCursor;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::ErrorEnvelope;
use authz::PolicyRouter;
use axum::Extension;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::CorrelationId;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(policy::verifier(), routes!(list))
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Daftar semua perusahaan untuk Verifikator, terbaru dulu (US-1916 AC1): nama badan usaha, NIB tersamar, status
/// verifikasi, asal, waktu, dan jumlah keanggotaan HR. Dapat disaring status dan dicari nama badan usaha atau NIB persis.
/// Tanpa NPWP, alamat, telepon, data HR, pesanan, invoice, ringkasan, atau hasil peserta. Perusahaan terhapus tidak
/// tampil. Anggota HR satu perusahaan: `GET /backoffice/v1/corporate-clients/{corporate_client_id}/hr-members`.
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-client-summaries",
    tag = "corporate-verification",
    operation_id = "corporate_client_summary_list",
    security(("bearer" = [])),
    params(CorporateClientSummaryParams),
    responses(
        (status = 200, description = "Daftar perusahaan.", body = CorporateClientSummaryListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah (termasuk token HR realm korporat), sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (cursor, limit, status, atau teks pencarian lebih dari 100 karakter).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    params: Result<Query<CorporateClientSummaryParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(p) = params.map_err(|_| {
            CorporateError::Validation(vec![FieldError::new(
                "$query",
                "invalid_format",
                "Parameter tidak valid",
            )])
        })?;
        let cursor = match p.cursor.as_deref().map(QueueCursor::parse) {
            None => None,
            Some(Some(c)) => Some(c),
            Some(None) => {
                return Err(CorporateError::Validation(vec![FieldError::new(
                    "cursor",
                    "invalid_format",
                    "Cursor tidak valid",
                )]));
            }
        };
        let search = service::search(p.q.as_deref())?;
        let (items, meta) = service::list(
            state.pool(),
            p.status.map(Into::into),
            search,
            cursor,
            p.limit,
        )
        .await?;
        let items = items
            .into_iter()
            .map(CorporateClientSummaryDto::from_view)
            .collect::<Result<Vec<_>, _>>()?;
        Ok((items, meta))
    }
    .await;
    match r {
        Ok((d, meta)) => {
            no_store(ApiSuccess(Success::page(d, meta).with_correlation_id(cid)).into_response())
        }
        Err(e) => {
            if let CorporateError::Internal(what) = &e {
                tracing::error!(error = *what, "corporate_client_summary_request_failed");
            }
            no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
        }
    }
}
