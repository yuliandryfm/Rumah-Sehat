//! Handler Back Office verifikasi tenaga kesehatan (US-203, `/backoffice/v1`, KEPUTUSAN-120). Semua rute hanya
//! Verifikator ([`verifier_policy`]); sub-peran lain termasuk Super Admin `403` (tercatat middleware), realm lain `401`.
//! Handler mengurai DTO, memanggil satu use case `review`, dan memetakan hasil ke envelope ADR-034. Respons `no-store`.

use super::review::{self, QueueFilter, ReviewDeps, ReviewError};
use super::review_domain::{self as domain, VerificationStatus};
use super::review_dto::{
    DtoError, HealthWorkerAffiliationEnvelope, HealthWorkerApplicationEnvelope,
    HealthWorkerDecisionEnvelope, HealthWorkerLicenseUrlEnvelope, HealthWorkerQueueEnvelope,
    HealthWorkerReasonsEnvelope, HwAffiliationRecordedDto, HwAffiliationRequest,
    HwApplicationDetailDto, HwApproveRequest, HwDecisionResultDto, HwLicenseDocumentUrlDto,
    HwQueueItemDto, HwReasonDto, HwRejectRequest, QueueParams,
};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::ErrorEnvelope;
use authz::{AdminSubRole, Policy, PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Json, Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::Serialize;
use utoipa_axum::routes;

/// Pola rute untuk security log dan audit (bukan URL berisi ID).
const QUEUE_ROUTE: &str = "/backoffice/v1/health-worker-verifications";
const DETAIL_ROUTE: &str = "/backoffice/v1/health-worker-verifications/{health_worker_id}";
const AFFILIATION_ROUTE: &str =
    "/backoffice/v1/health-worker-verifications/{health_worker_id}/affiliation-confirmation";
const APPROVE_ROUTE: &str = "/backoffice/v1/health-worker-verifications/{health_worker_id}/approve";
const REJECT_ROUTE: &str = "/backoffice/v1/health-worker-verifications/{health_worker_id}/reject";
const LICENSE_URL_ROUTE: &str =
    "/backoffice/v1/health-worker-licenses/{license_id}/document-download-url";
const REASONS_ROUTE: &str = "/backoffice/v1/health-worker-verification-reasons";

/// Verifikasi tenaga kesehatan (antrean, detail, berkas STR/SIP, konfirmasi afiliasi, setuju/tolak, daftar alasan):
/// hanya Verifikator (US-203 "Sebagai Verifikator", BR-005; pola pendaftaran rekanan US-205 TD-90). Sub-peran lain,
/// termasuk Super Admin, `403` dan tercatat di security log oleh middleware kebijakan.
pub(super) fn verifier_policy() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Verifier])
}

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(verifier_policy(), routes!(queue))
        .routes(verifier_policy(), routes!(detail))
        .routes(verifier_policy(), routes!(record_affiliation))
        .routes(verifier_policy(), routes!(approve))
        .routes(verifier_policy(), routes!(reject))
        .routes(verifier_policy(), routes!(license_document_url))
        .routes(verifier_policy(), routes!(rejection_reasons))
}

fn deps(state: &AppState) -> ReviewDeps<'_> {
    ReviewDeps {
        pool: state.pool(),
        clock: state.clock(),
        files: state.files(),
    }
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: ReviewError) -> Response {
    if let ReviewError::Internal(what) = &e {
        tracing::error!(error = *what, "health_worker_verification_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn ok<T: Serialize>(cid: CorrelationId, d: T) -> Response {
    no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response())
}

/// Galat pembacaan badan JSON. Teks galat serde tidak diteruskan (dapat memuat nilai masukan).
fn body_error(e: &JsonRejection) -> ReviewError {
    match e {
        e if crate::http_support::json_body_too_large(e) => ReviewError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => ReviewError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => ReviewError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => ReviewError::BadRequest,
    }
}

/// ID di path yang bukan UUID = tidak ada (404).
fn path_id(raw: &str) -> Result<Uuid, ReviewError> {
    Uuid::parse_str(raw).map_err(|_| ReviewError::NotFound)
}

fn dto_error(_: DtoError) -> ReviewError {
    ReviewError::Internal("health_worker_verification_dto")
}

const AUTH_401: &str = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.";
const ROLE_403: &str = "Bukan Verifikator (termasuk Super Admin).";

/// Antrean pengajuan tenaga kesehatan (bawaan Menunggu verifikasi), terlama lebih dulu (US-203 AC1).
#[utoipa::path(
    get,
    path = "/backoffice/v1/health-worker-verifications",
    tag = "health-worker-verification",
    operation_id = "health_worker_verification_queue",
    security(("bearer" = [])),
    params(QueueParams),
    responses(
        (status = 200, description = "Antrean.", body = HealthWorkerQueueEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn queue(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<QueueParams>, QueryRejection>,
) -> Response {
    let Ok(Query(p)) = params else {
        return fail(
            &state,
            cid,
            ReviewError::Validation(vec![FieldError::new(
                "$query",
                "invalid_format",
                "Parameter tidak valid",
            )]),
        );
    };
    let filter = QueueFilter {
        status: p
            .status
            .map_or(VerificationStatus::Pending, VerificationStatus::from),
        profession: p.profession.map(|x| x.as_str()),
        cursor: p.cursor.as_deref(),
        limit: p.limit,
    };
    let r = async {
        let (items, meta) = review::queue(&deps(&state), &principal, QUEUE_ROUTE, filter).await?;
        let items = items
            .into_iter()
            .map(|i| HwQueueItemDto::from_item(i).map_err(dto_error))
            .collect::<Result<Vec<_>, _>>()?;
        Ok::<_, ReviewError>((items, meta))
    }
    .await;
    match r {
        Ok((items, meta)) => no_store(
            ApiSuccess(Success::page(items, meta).with_correlation_id(cid)).into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// Detail pengajuan dengan nomor STR/SIP dan konfirmasi afiliasi (US-203 AC1). Membuka detail tercatat E-05 lebih dulu.
#[utoipa::path(
    get,
    path = "/backoffice/v1/health-worker-verifications/{health_worker_id}",
    tag = "health-worker-verification",
    operation_id = "health_worker_verification_get",
    security(("bearer" = [])),
    params(("health_worker_id" = String, Path, description = "ID tenaga kesehatan (UUID).")),
    responses(
        (status = 200, description = "Detail pengajuan.", body = HealthWorkerApplicationEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pengajuan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let v = review::detail(&deps(&state), &principal, DETAIL_ROUTE, id).await?;
        HwApplicationDetailDto::from_view(v).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mencatat konfirmasi afiliasi dari klinik penaung: tanggal, cara konfirmasi, nama petugas klinik (US-203 AC1).
/// Pencatatan ulang selama Menunggu verifikasi memperbarui catatan yang sama. Dicatat E-10.
#[utoipa::path(
    post,
    path = "/backoffice/v1/health-worker-verifications/{health_worker_id}/affiliation-confirmation",
    tag = "health-worker-verification",
    operation_id = "health_worker_verification_affiliation",
    security(("bearer" = [])),
    params(("health_worker_id" = String, Path, description = "ID tenaga kesehatan (UUID).")),
    request_body(content = HwAffiliationRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Konfirmasi afiliasi tersimpan.", body = HealthWorkerAffiliationEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pengajuan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3173: pengajuan tidak lagi Menunggu verifikasi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Tanggal bukan YYYY-MM-DD atau setelah hari ini (WIB), cara konfirmasi atau nama petugas kosong atau terlalu panjang.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn record_affiliation(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<HwAffiliationRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let Json(req) = body.map_err(|e| body_error(&e))?;
        let input = domain::validate_affiliation(
            &req.confirmed_on,
            &req.confirmation_method,
            &req.clinic_officer_name,
            state.clock().now(),
        )
        .map_err(ReviewError::Validation)?;
        let v = review::record_affiliation(&deps(&state), &principal, AFFILIATION_ROUTE, id, input)
            .await?;
        HwAffiliationRecordedDto::from_view(&v).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Menyetujui pengajuan (US-203 AC1, AC2; BR-102): tenaga kesehatan Disetujui dan dokumen terbuka Disetujui.
#[utoipa::path(
    post,
    path = "/backoffice/v1/health-worker-verifications/{health_worker_id}/approve",
    tag = "health-worker-verification",
    operation_id = "health_worker_verification_approve",
    security(("bearer" = [])),
    params(("health_worker_id" = String, Path, description = "ID tenaga kesehatan (UUID).")),
    request_body(content = HwApproveRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Disetujui.", body = HealthWorkerDecisionEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pengajuan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3170: konfirmasi afiliasi klinik belum dicatat untuk pengajuan ini (US-203 AC2). 3171: STR atau SIP sudah berakhir (BR-102). 3172: berkas STR atau SIP belum lengkap. 3173: pengajuan sudah diputuskan (keputusan pertama menang). 3174: dokumen pengajuan berubah sejak dibuka.", body = ErrorEnvelope, content_type = "application/json",
            examples(
                ("affiliation_not_recorded" = (summary = "Konfirmasi afiliasi belum dicatat", value = json!({
                    "metadata": {"rc": "3170", "message": "Catat konfirmasi afiliasi dari klinik sebelum menyetujui"},
                    "data": {}
                }))),
                ("already_decided" = (summary = "Sudah diputuskan", value = json!({
                    "metadata": {"rc": "3173", "message": "Pengajuan tenaga kesehatan ini sudah diputuskan"},
                    "data": {}
                })))
            )
        ),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak lengkap atau bertipe salah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn approve(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<HwApproveRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let Json(req) = body.map_err(|e| body_error(&e))?;
        let v = review::approve(
            &deps(&state),
            &principal,
            APPROVE_ROUTE,
            id,
            &req.documents_version,
        )
        .await?;
        HwDecisionResultDto::from_view(&v).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Menolak pengajuan dengan kode alasan dari daftar (US-203 AC3); tenaga kesehatan dapat memperbaiki pengajuan.
#[utoipa::path(
    post,
    path = "/backoffice/v1/health-worker-verifications/{health_worker_id}/reject",
    tag = "health-worker-verification",
    operation_id = "health_worker_verification_reject",
    security(("bearer" = [])),
    params(("health_worker_id" = String, Path, description = "ID tenaga kesehatan (UUID).")),
    request_body(content = HwRejectRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Ditolak.", body = HealthWorkerDecisionEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pengajuan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3173: pengajuan sudah diputuskan (keputusan pertama menang). 3174: dokumen pengajuan berubah sejak dibuka.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan kosong atau di luar daftar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn reject(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<HwRejectRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let Json(req) = body.map_err(|e| body_error(&e))?;
        let v = review::reject(
            &deps(&state),
            &principal,
            REJECT_ROUTE,
            id,
            &req.reason_code,
            &req.documents_version,
        )
        .await?;
        HwDecisionResultDto::from_view(&v).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// URL unduh berkas STR, SIP, atau dokumen penugasan berumur pendek (US-203 AC1; ADR-018 butir 3). E-05 tercatat
/// sebelum URL terbit; gagal mencatat = tidak ada URL. Dokumen tanpa berkas = `404`.
#[utoipa::path(
    post,
    path = "/backoffice/v1/health-worker-licenses/{license_id}/document-download-url",
    tag = "health-worker-verification",
    operation_id = "health_worker_license_document_download_url",
    security(("bearer" = [])),
    params(("license_id" = String, Path, description = "ID dokumen izin (UUID).")),
    responses(
        (status = 200, description = "URL unduh berumur pendek.", body = HealthWorkerLicenseUrlEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Dokumen, pengajuan, atau berkas tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn license_document_url(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let t =
            review::license_document_url(&deps(&state), &principal, LICENSE_URL_ROUTE, id).await?;
        HwLicenseDocumentUrlDto::from_ticket(t).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Daftar alasan penolakan aktif (hanya baca; dikelola lewat migrasi data, daftar draf US-203 AC3).
#[utoipa::path(
    get,
    path = "/backoffice/v1/health-worker-verification-reasons",
    tag = "health-worker-verification",
    operation_id = "health_worker_verification_reason_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Daftar alasan penolakan.", body = HealthWorkerReasonsEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn rejection_reasons(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    match review::rejection_reasons(&deps(&state), &principal, REASONS_ROUTE).await {
        Ok(v) => no_store(
            ApiSuccess(
                Success::list(
                    v.into_iter()
                        .map(HwReasonDto::from_view)
                        .collect::<Vec<_>>(),
                )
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

    #[test]
    fn route_constants_match_registered_paths_and_every_route_is_verifier_only() {
        let router = router();
        let entries: Vec<_> = router.registry().iter().collect();
        assert_eq!(entries.len(), 7);
        for (_, policy) in &entries {
            assert_eq!(*policy, &verifier_policy());
        }
        let paths: Vec<String> = entries.iter().map(|((_m, p), _)| p.to_string()).collect();
        for r in [
            QUEUE_ROUTE,
            DETAIL_ROUTE,
            AFFILIATION_ROUTE,
            APPROVE_ROUTE,
            REJECT_ROUTE,
            LICENSE_URL_ROUTE,
            REASONS_ROUTE,
        ] {
            assert!(paths.iter().any(|p| p == r), "{r}");
        }
    }
}
