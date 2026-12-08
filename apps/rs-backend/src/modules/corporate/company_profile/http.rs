//! Handler Profil perusahaan (CR-054 paket 1): `GET /v1/corporate/company-profile`, kebijakan
//! `policy::hr_company_profile` (HR perusahaan Aktif, Menunggu verifikasi, atau Ditolak; Nonaktif `401` `2004`, token
//! realm lain `401`, oleh middleware). Tanpa parameter path, query, atau isi: perusahaan selalu dari keanggotaan sesi
//! (ADR-028 butir 1); query apa pun diabaikan karena tidak diekstrak. Terdaftar di harness isolasi
//! `tests/corporate_isolation.rs` (H-18). Respons `no-store`.

use super::dto::{CorporateCompanyProfileDto, CorporateCompanyProfileEnvelope};
use super::service;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::ErrorEnvelope;
use authz::{CorporateScope, PolicyRouter};
use axum::Extension;
use axum::extract::State;
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::Success;
use foundation::CorrelationId;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(policy::hr_company_profile(), routes!(company_profile))
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Profil perusahaan Anda (hanya baca): nama badan usaha, NIB, NPWP tersamar, alamat dan telepon kantor, status, asal
/// pendaftaran, waktu pengajuan terakhir, sejak kapan Aktif, dokumen verifikasi (jenis dan waktu unggah, tanpa berkas),
/// dan jumlah HR aktif. Juga untuk perusahaan yang menunggu verifikasi atau ditolak.
#[utoipa::path(
    get,
    path = "/v1/corporate/company-profile",
    tag = "corporate-company-profile",
    operation_id = "corporate_company_profile",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Profil perusahaan pemanggil.", body = CorporateCompanyProfileEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Perusahaan tidak ditemukan (dihapus saat permintaan berjalan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn company_profile(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
) -> Response {
    let r = async {
        let v = service::profile(state.pool(), &scope).await?;
        CorporateCompanyProfileDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => {
            if let CorporateError::Internal(what) = &e {
                tracing::error!(error = *what, "corporate_company_profile_request_failed");
            }
            no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
        }
    }
}
