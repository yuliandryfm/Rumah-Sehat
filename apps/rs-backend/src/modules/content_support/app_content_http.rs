//! Konten di aplikasi pasien (US-1102; `openapi/pasien.json`): banner, halaman info, artikel, dan promo kanal
//! aplikasi (`app`, `app_and_site`) yang sedang tayang. Tanpa login (AC1 "boleh belum masuk"; ADR-012 butir 3,
//! UP-21), dengan batas laju yang sama dengan jalur konten publik situs (ADR-027 butir 5) dan `Cache-Control:
//! no-store`. Kontrak isi sama dengan jalur situs (`PublicContentDto`): Markdown yang lolos aturan render aman saat
//! simpan (F1-T111, M-40) dan gambar lewat endpoint gambar publik backend. Tidak ada aksi sensitif (tanpa audit).

use super::dto::{
    AppListParams, PublicContentDto, PublicContentEnvelope, PublicContentListEnvelope,
};
use super::error::ContentError;
use super::http::{content_id, fail, no_store, public_limit, public_respond, query_error};
use super::policy;
use super::service::{self, AppQuery};
use crate::app::AppState;
use crate::http_support::{ApiSuccess, ClientAddr};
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
        .routes(policy::app_content(), routes!(app_items))
        .routes(policy::app_content(), routes!(app_item))
}

/// Daftar konten aplikasi pasien yang sedang tayang, urut jadwal tayang terbaru (US-1102 AC1): banner untuk beranda
/// (`content_type=banner`), daftar artikel (`content_type=article`), halaman info, dan promo. Tanpa login.
#[utoipa::path(
    get,
    path = "/patient/v1/contents",
    tag = "content",
    operation_id = "app_content_list",
    params(AppListParams),
    responses(
        (status = 200, description = "Daftar konten tayang.", body = PublicContentListEnvelope, content_type = "application/json"),
        (status = 422, description = "Saringan tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas laju terlampaui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn app_items(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    addr: ClientAddr,
    params: Result<Query<AppListParams>, QueryRejection>,
) -> Response {
    if let Err(e) = public_limit(&state, addr, "/patient/v1/contents") {
        return no_store(fail(&state, cid, e));
    }
    let Query(p) = match params {
        Ok(p) => p,
        Err(e) => return no_store(fail(&state, cid, query_error(&e))),
    };
    let Ok(cursor) = p.cursor.as_deref().map(Uuid::parse_str).transpose() else {
        return no_store(fail(
            &state,
            cid,
            ContentError::Validation(vec![FieldError::new(
                "cursor",
                "invalid_format",
                "Cursor tidak valid",
            )]),
        ));
    };
    let q = AppQuery {
        content_type: p.content_type,
        cursor,
        limit: p.limit,
    };
    no_store(
        match service::app_items(state.pool(), state.clock(), q).await {
            Ok((items, meta)) => match items
                .into_iter()
                .map(PublicContentDto::from_public)
                .collect::<Result<Vec<_>, _>>()
            {
                Ok(d) => {
                    ApiSuccess(Success::page(d, meta).with_correlation_id(cid)).into_response()
                }
                Err(_) => fail(&state, cid, ContentError::Internal("timestamp_format")),
            },
            Err(e) => fail(&state, cid, e),
        },
    )
}

/// Satu konten aplikasi pasien yang sedang tayang (misalnya artikel tujuan banner). Tidak ada, tidak sedang tayang,
/// atau bukan kanal aplikasi = 404 yang sama (US-1102 AC2: aplikasi menampilkan "konten tidak tersedia").
#[utoipa::path(
    get,
    path = "/patient/v1/contents/{content_id}",
    tag = "content",
    operation_id = "app_content_get",
    params(("content_id" = String, Path, description = "ID konten (UUID)")),
    responses(
        (status = 200, description = "Konten yang sedang tayang.", body = PublicContentEnvelope, content_type = "application/json"),
        (status = 404, description = "Tidak ada atau tidak sedang tayang di aplikasi (tidak dibedakan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas laju terlampaui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn app_item(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    addr: ClientAddr,
    Path(raw): Path<String>,
) -> Response {
    if let Err(e) = public_limit(&state, addr, "/patient/v1/contents/{content_id}") {
        return no_store(fail(&state, cid, e));
    }
    let r = match content_id(&raw) {
        Ok(id) => service::app_item(state.pool(), state.clock(), id).await,
        Err(e) => Err(e),
    };
    public_respond(&state, cid, r)
}
