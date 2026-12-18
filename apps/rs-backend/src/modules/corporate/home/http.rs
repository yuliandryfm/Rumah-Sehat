//! Handler kerangka dan Beranda member area HR:
//!
//! - `GET /v1/corporate/me` (TD-500): kebijakan `policy::hr_shell` (HR perusahaan Aktif, Menunggu verifikasi, atau
//!   Ditolak; Nonaktif `401` `2004`, token realm lain `401`, oleh middleware).
//! - `GET /v1/corporate/home-summary` (KEPUTUSAN-1439): kebijakan `policy::hr_home` (HR perusahaan Aktif; Menunggu
//!   verifikasi/Ditolak `403`).
//!
//! Tanpa parameter path, query, atau isi: perusahaan selalu dari keanggotaan sesi (ADR-028 butir 1); query apa pun
//! diabaikan karena tidak diekstrak. Kedua rute terdaftar di harness isolasi `tests/corporate_isolation.rs` (H-18).
//! Respons `no-store`.

use super::dto::{
    CorporateHomeSummaryDto, CorporateHomeSummaryEnvelope, CorporateMeDto, CorporateMeEnvelope,
};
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
    PolicyRouter::new()
        .routes(policy::hr_shell(), routes!(me))
        .routes(policy::hr_home(), routes!(home_summary))
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: CorporateError) -> Response {
    if let CorporateError::Internal(what) = &e {
        tracing::error!(error = *what, "corporate_home_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

/// Kerangka member area HR: nama badan usaha dan status perusahaan Anda (kartu perusahaan di navigasi samping) dan
/// nama Anda (kepala halaman). Juga untuk perusahaan yang menunggu verifikasi atau ditolak. Tanpa email dan tanpa ID.
#[utoipa::path(
    get,
    path = "/v1/corporate/me",
    tag = "corporate-home",
    operation_id = "corporate_me",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Perusahaan dan HR pemanggil.", body = CorporateMeEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Perusahaan tidak ditemukan (dihapus saat permintaan berjalan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn me(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
) -> Response {
    match service::shell(state.pool(), &scope).await {
        Ok(v) => no_store(
            ApiSuccess(Success::ok(CorporateMeDto::from(v)).with_correlation_id(cid))
                .into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// Ringkasan Beranda perusahaan Anda (KEPUTUSAN-1439): invoice belum lunas (jumlah, total, lewat jatuh tempo, jatuh
/// tempo terdekat, dan paling banyak 5 invoice), pesanan per status, nilai pesanan tahun ini, peserta dan grup, jumlah
/// HR aktif, serta jadwal terdekat pesanan Terjadwal (paling banyak 3). Hanya data perusahaan Anda; tanpa data peserta,
/// hasil pemeriksaan, atau data kesehatan.
#[utoipa::path(
    get,
    path = "/v1/corporate/home-summary",
    tag = "corporate-home",
    operation_id = "corporate_home_summary",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Ringkasan Beranda.", body = CorporateHomeSummaryEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn home_summary(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
) -> Response {
    let r = async {
        let v = service::summary(state.pool(), state.clock(), &scope).await?;
        CorporateHomeSummaryDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}
