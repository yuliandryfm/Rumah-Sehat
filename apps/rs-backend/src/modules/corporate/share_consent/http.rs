//! Handler persetujuan berbagi ringkasan hasil oleh peserta tertaut (US-1913), realm `pasien`:
//! `GET` dan `PUT /patient/v1/corporate-services/{corporate_order_id}/result-sharing-consent`. Kebijakan
//! `policy::patient_share_consent`. Respons `no-store`.

use super::dto::{
    ResultSharingConsentDto, ResultSharingConsentEnvelope, ResultSharingConsentRequest,
};
use super::service::{self as svc, Deps};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::ErrorEnvelope;
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, Path, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(
        policy::patient_share_consent(),
        routes!(get_share_consent, put_share_consent),
    )
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: CorporateError) -> Response {
    if let CorporateError::Internal(what) = &e {
        tracing::error!(error = *what, "corporate_share_consent_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn deps(state: &AppState) -> Deps<'_> {
    Deps {
        pool: state.pool(),
        clock: state.clock(),
        drafts: state.consent_draft_policy(),
    }
}

/// ID pesanan bukan UUID = tidak ada (404, sama dengan pesanan yang tidak ditautkan pemanggil, KU-03).
fn order_id(raw: &str) -> Result<Uuid, CorporateError> {
    Uuid::parse_str(raw).map_err(|_| CorporateError::NotFound)
}

fn body_error(e: &JsonRejection) -> CorporateError {
    match e {
        e if crate::http_support::json_body_too_large(e) => CorporateError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => CorporateError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => CorporateError::Validation(vec![FieldError::new(
            "$body",
            "invalid_format",
            "Isi permintaan tidak sesuai: consent_text_version_id dan decision (granted atau withdrawn) wajib diisi",
        )]),
        _ => CorporateError::BadRequest,
    }
}

fn respond(
    state: &AppState,
    cid: CorrelationId,
    r: Result<ResultSharingConsentDto, CorporateError>,
) -> Response {
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(state, cid, e),
    }
}

/// Persetujuan berbagi ringkasan hasil untuk layanan korporat yang Anda tautkan (US-1913 AC1): perusahaan penerima,
/// teks persetujuan yang berlaku (tujuan dan jenis ringkasan; draf sampai L-18), dan keputusan terakhir Anda. Bawaan
/// tidak berbagi. `identity_status` = `identity_verification_required` bila identitas Anda perlu diverifikasi sebelum
/// persetujuan dapat diberikan atau berlaku; `sharing` hanya `true` bila persetujuan Anda berlaku saat ini. Pesanan
/// yang tidak Anda tautkan = `404`.
#[utoipa::path(
    get,
    path = "/patient/v1/corporate-services/{corporate_order_id}/result-sharing-consent",
    tag = "corporate-service",
    operation_id = "patient_corporate_result_sharing_consent_get",
    security(("bearer" = [])),
    params(("corporate_order_id" = String, Path, description = "ID pesanan korporat (UUID) dari daftar layanan korporat.")),
    responses(
        (status = 200, description = "Keadaan persetujuan berbagi.", body = ResultSharingConsentEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan akun pasien.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: pesanan tidak ada atau tidak ditautkan akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia (termasuk teks persetujuan belum tersedia).", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn get_share_consent(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = order_id(&raw)?;
        ResultSharingConsentDto::from_view(svc::view(&deps(&state), &principal, id).await?)
    }
    .await;
    respond(&state, cid, r)
}

/// Beri atau tarik persetujuan berbagi ringkasan hasil (US-1913 AC2). Bukti tersimpan per versi teks; penarikan
/// berlaku ke depan. Keputusan yang sama atas versi yang sama tidak dicatat ulang. Versi teks bukan versi berlaku =
/// `409 3106`. Memberi persetujuan mensyaratkan identitas Anda "Disetujui" dengan nama dan tanggal lahir sama dengan
/// data peserta dari perusahaan; selain itu `404` (menarik tidak bersyarat).
#[utoipa::path(
    put,
    path = "/patient/v1/corporate-services/{corporate_order_id}/result-sharing-consent",
    tag = "corporate-service",
    operation_id = "patient_corporate_result_sharing_consent_put",
    security(("bearer" = [])),
    params(("corporate_order_id" = String, Path, description = "ID pesanan korporat (UUID) dari daftar layanan korporat.")),
    request_body(content = ResultSharingConsentRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Keputusan tersimpan (atau sudah sama).", body = ResultSharingConsentEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan akun pasien.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: pesanan tidak ada atau tidak ditautkan akun ini (KU-03); untuk memberi persetujuan juga bila identitas akun belum Disetujui atau nama/tanggal lahirnya tidak sama dengan data peserta.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3106: teks persetujuan telah berubah; muat ulang lalu putuskan kembali.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia (termasuk teks persetujuan belum tersedia).", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn put_share_consent(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<ResultSharingConsentRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let id = order_id(&raw)?;
        let Json(req) = body.map_err(|e| body_error(&e))?;
        let version = Uuid::parse_str(&req.consent_text_version_id).map_err(|_| {
            CorporateError::Validation(vec![FieldError::new(
                "consent_text_version_id",
                "invalid_format",
                "Versi teks persetujuan harus berupa UUID",
            )])
        })?;
        ResultSharingConsentDto::from_view(
            svc::decide(&deps(&state), &principal, id, version, req.decision.into()).await?,
        )
    }
    .await;
    respond(&state, cid, r)
}
