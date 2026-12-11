//! Handler penonaktifan dan pengaktifan kembali perusahaan (US-1916 AC2, TD-51), kebijakan `policy::verifier()` (realm
//! `admin`, sub-peran Verifikator; sub-peran lain `403`, token realm lain termasuk HR `korporat` `401`, oleh
//! middleware). Handler hanya mengurai DTO, memanggil satu fungsi `service`, dan memetakan hasil ke envelope ADR-034.
//! Semua respons `no-store`.

use super::service::{self, ChangedView, Direction, HistoryItemView};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::dto::CorporateStatusDto;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{CorporateClientStatus, PolicyRouter, Principal};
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
        .routes(policy::verifier(), routes!(deactivate))
        .routes(policy::verifier(), routes!(reactivate))
        .routes(policy::verifier(), routes!(history))
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: CorporateError) -> Response {
    if let CorporateError::Internal(what) = &e {
        tracing::error!(error = *what, "corporate_status_change_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn ok<T: Serialize>(cid: CorrelationId, d: T) -> Response {
    no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response())
}

fn body_error(e: &JsonRejection) -> CorporateError {
    match e {
        e if crate::http_support::json_body_too_large(e) => CorporateError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => CorporateError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => CorporateError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => CorporateError::BadRequest,
    }
}

fn path_id(raw: &str) -> Result<Uuid, CorporateError> {
    Uuid::parse_str(raw).map_err(|_| CorporateError::NotFound)
}

fn ts(t: OffsetDateTime) -> Result<String, CorporateError> {
    t.format(&Rfc3339)
        .map_err(|_| CorporateError::Internal("timestamp"))
}

const fn status_dto(s: CorporateClientStatus) -> CorporateStatusDto {
    match s {
        CorporateClientStatus::PendingVerification => CorporateStatusDto::PendingVerification,
        CorporateClientStatus::Active => CorporateStatusDto::Active,
        CorporateClientStatus::Rejected => CorporateStatusDto::Rejected,
        CorporateClientStatus::Inactive => CorporateStatusDto::Inactive,
    }
}

/// Isian penonaktifan atau pengaktifan kembali.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateStatusChangeRequest {
    /// Alasan tertulis petugas, 1–500 karakter setelah dipangkas. Tersimpan di riwayat status perusahaan; tidak dicatat
    /// di audit log (hanya nama field). Jangan menulis data pribadi.
    #[schema(min_length = 1, max_length = 500)]
    reason: String,
}

/// Hasil perubahan status perusahaan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateStatusChangeDto {
    status_change_id: String,
    corporate_client_id: String,
    /// Status perusahaan sesudah perubahan.
    status: CorporateStatusDto,
    #[schema(format = DateTime)]
    changed_at: String,
}

impl CorporateStatusChangeDto {
    fn from_view(v: ChangedView) -> Result<Self, CorporateError> {
        Ok(Self {
            status_change_id: v.status_change_id.hyphenated().to_string(),
            corporate_client_id: v.corporate_client_id.hyphenated().to_string(),
            status: status_dto(v.status),
            changed_at: ts(v.changed_at)?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons perubahan status perusahaan.
    CorporateStatusChangeEnvelope {
        data: CorporateStatusChangeDto
    }
);

/// Satu baris riwayat status.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateStatusHistoryItemDto {
    status_change_id: String,
    from_status: CorporateStatusDto,
    to_status: CorporateStatusDto,
    /// Alasan tertulis petugas.
    reason: String,
    #[schema(format = DateTime)]
    changed_at: String,
}

/// Status perusahaan saat ini beserta riwayat penonaktifan dan pengaktifan kembali (paling banyak 20, terbaru dulu).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateStatusHistoryDto {
    status: CorporateStatusDto,
    items: Vec<CorporateStatusHistoryItemDto>,
}

impl CorporateStatusHistoryDto {
    fn from_view(
        status: CorporateClientStatus,
        items: Vec<HistoryItemView>,
    ) -> Result<Self, CorporateError> {
        Ok(Self {
            status: status_dto(status),
            items: items
                .into_iter()
                .map(|i| {
                    Ok(CorporateStatusHistoryItemDto {
                        status_change_id: i.status_change_id.hyphenated().to_string(),
                        from_status: status_dto(i.from_status),
                        to_status: status_dto(i.to_status),
                        reason: i.reason,
                        changed_at: ts(i.changed_at)?,
                    })
                })
                .collect::<Result<Vec<_>, CorporateError>>()?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons riwayat status perusahaan.
    CorporateStatusHistoryEnvelope {
        data: CorporateStatusHistoryDto
    }
);

async fn run(
    state: &AppState,
    principal: &Principal,
    raw: &str,
    body: Result<Json<CorporateStatusChangeRequest>, JsonRejection>,
    direction: Direction,
) -> Result<CorporateStatusChangeDto, CorporateError> {
    let id = path_id(raw)?;
    let Json(req) = body.map_err(|e| body_error(&e))?;
    let reason = service::validate_reason(&req.reason)?;
    let v = service::change(
        state.pool(),
        state.clock(),
        principal,
        id,
        direction,
        reason,
    )
    .await?;
    CorporateStatusChangeDto::from_view(v)
}

/// Menonaktifkan perusahaan Aktif (US-1916 AC2). Sesudah tersimpan, setiap permintaan HR perusahaan itu ditolak `401`
/// `2004` (KU-10), termasuk sesi yang sedang terbuka. Pesanan, invoice, dan pembayaran tidak diubah (PT-63).
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-clients/{corporate_client_id}/deactivate",
    tag = "corporate-verification",
    operation_id = "corporate_client_deactivate",
    security(("bearer" = [])),
    params(("corporate_client_id" = String, Path, description = "ID perusahaan (UUID).")),
    request_body(content = CorporateStatusChangeRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Perusahaan dinonaktifkan.", body = CorporateStatusChangeEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah (termasuk token HR realm korporat), sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Perusahaan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: perusahaan tidak berstatus Aktif (menunggu verifikasi, ditolak, atau sudah nonaktif).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi batas.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan kosong, lebih dari 500 karakter, atau memuat karakter kontrol.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn deactivate(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<CorporateStatusChangeRequest>, JsonRejection>,
) -> Response {
    match run(&state, &principal, &raw, body, Direction::Deactivate).await {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengaktifkan kembali perusahaan Nonaktif (TD-51). Ditolak bila NIB perusahaan sudah dipakai perusahaan Aktif lain
/// (`[USER]` Q22 = A); Verifikator menyelesaikannya manual.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-clients/{corporate_client_id}/reactivate",
    tag = "corporate-verification",
    operation_id = "corporate_client_reactivate",
    security(("bearer" = [])),
    params(("corporate_client_id" = String, Path, description = "ID perusahaan (UUID).")),
    request_body(content = CorporateStatusChangeRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Perusahaan aktif kembali.", body = CorporateStatusChangeEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah (termasuk token HR realm korporat), sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Perusahaan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: perusahaan tidak berstatus Nonaktif. 3116: NIB perusahaan sudah dipakai perusahaan Aktif lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi batas.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan kosong, lebih dari 500 karakter, atau memuat karakter kontrol.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn reactivate(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<CorporateStatusChangeRequest>, JsonRejection>,
) -> Response {
    match run(&state, &principal, &raw, body, Direction::Reactivate).await {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Status perusahaan saat ini dan riwayat penonaktifan/pengaktifan kembali (paling banyak 20, terbaru dulu) beserta
/// alasan tertulis petugas. Perusahaan terhapus `404`.
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-clients/{corporate_client_id}/status-changes",
    tag = "corporate-verification",
    operation_id = "corporate_client_status_history",
    security(("bearer" = [])),
    params(("corporate_client_id" = String, Path, description = "ID perusahaan (UUID).")),
    responses(
        (status = 200, description = "Status dan riwayat.", body = CorporateStatusHistoryEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah (termasuk token HR realm korporat), sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Perusahaan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn history(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let (status, items) = service::history(state.pool(), id).await?;
        CorporateStatusHistoryDto::from_view(status, items)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}
