//! Handler hasil lab sisi pasien (`/patient/v1`, US-902; nilai terstruktur TD-1100). Setiap rute berkebijakan
//! (`policy.rs`); token, status akun, dan sesi ditegakkan middleware `authz` sebelum handler. Handler hanya mengurai
//! path, memanggil satu fungsi service, dan memetakan hasil ke envelope ADR-034. Respons tidak boleh disimpan cache (data klinis, URL unduh rahasia).

use super::dto::{
    CorporateLabResultDto, CorporateLabResultListEnvelope, LabResultDownloadDto,
    LabResultDownloadEnvelope, LabResultDto, LabResultListEnvelope, LabResultVersionDetailDto,
    LabResultVersionDetailEnvelope, PageParams,
};
use super::error::LabResultError;
use super::policy;
use super::service::{self as svc, Ctx};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::ErrorEnvelope;
use crate::rate_limit::Verdict;
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use observability::security;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::patient(), routes!(lab_results))
        .routes(policy::patient(), routes!(corporate_lab_results))
        .routes(policy::patient(), routes!(lab_result_version))
        .routes(policy::patient(), routes!(lab_result_download_url))
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: LabResultError) -> Response {
    // Hanya nama bagian: tanpa ID, URL, atau isi hasil di log.
    if let LabResultError::Internal(what) = &e {
        tracing::error!(error = *what, "lab_result_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn ctx(state: &AppState) -> Ctx<'_> {
    Ctx {
        pool: state.pool(),
        clock: state.clock(),
        storage: state.files(),
        keyring: state.lab_result_keyring(),
    }
}

macro_rules! tri {
    ($state:expr, $cid:expr, $e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return fail($state, $cid, e),
        }
    };
}

/// Hasil lab pendaftaran lab milik akun pemanggil dan anggota keluarganya (US-902 AC1), termasuk anggota keluarga yang
/// sudah dihapus (hanya baca, KEPUTUSAN-2801), hasil terbaru lebih dulu, masing-masing dengan semua versinya (versi lama ditandai `corrected`, US-901 AC3). Tanpa nilai hasil; PDF diunduh
/// lewat URL per versi. Berpaginasi kursor per hasil: halaman berikutnya dengan `cursor` = `data.next_cursor`.
#[utoipa::path(
    get,
    path = "/patient/v1/lab-results",
    tag = "lab-result",
    operation_id = "lab_result_list",
    security(("bearer" = [])),
    params(PageParams),
    responses(
        (status = 200, description = "Satu halaman hasil lab (kosong bila belum ada).", body = LabResultListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan akun pasien.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: parameter tidak valid (`cursor` rusak, `limit` di luar 1-100, parameter tidak dikenal).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn lab_results(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<PageParams>, QueryRejection>,
) -> Response {
    let Query(p) = tri!(
        &state,
        cid,
        params.map_err(|_| LabResultError::Validation(vec![FieldError::new(
            "$query",
            "invalid_format",
            "Parameter tidak valid",
        )]))
    );
    let limit = tri!(&state, cid, svc::page_size(p.limit));
    let after = tri!(
        &state,
        cid,
        p.cursor.as_deref().map(svc::parse_cursor).transpose()
    );
    let page = tri!(
        &state,
        cid,
        svc::list(&ctx(&state), &principal, after, limit).await
    );
    let items = tri!(
        &state,
        cid,
        page.items
            .into_iter()
            .map(LabResultDto::from_view)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| LabResultError::Internal("dto"))
    );
    no_store(ApiSuccess(Success::page(items, page.meta).with_correlation_id(cid)).into_response())
}

/// Hasil lab pemeriksaan korporat (MCU dari perusahaan) milik akun pemanggil sebagai peserta (US-1915 AC1, AC4): hanya
/// peserta yang tertaut ke akun ini lewat undangan, dan hanya setelah klinik atau Layanan Pelanggan mencatat peserta
/// hadir dengan identitas dicocokkan di lokasi layanan, dan hanya bila identitas akun ini sudah disetujui (verifikasi
/// identitas) dengan nama lengkap dan tanggal lahir yang sama dengan data peserta dari perusahaan. Hasil yang belum
/// memenuhi syarat itu tidak tampil. Hasil yang
/// sudah tampil tetap tampil walau peserta kemudian dihapus atau dianonimkan dari pesanan perusahaan. Hasil terbaru
/// lebih dulu, masing-masing dengan semua versinya; tanpa nilai hasil. Nilai dan PDF dibuka lewat
/// `GET /patient/v1/lab-result-versions/{version_id}` dan `POST .../download-url`. Berpaginasi kursor per hasil.
#[utoipa::path(
    get,
    path = "/patient/v1/corporate-lab-results",
    tag = "lab-result",
    operation_id = "corporate_lab_result_list",
    security(("bearer" = [])),
    params(PageParams),
    responses(
        (status = 200, description = "Satu halaman hasil lab pemeriksaan korporat (kosong bila belum ada atau belum dirilis).", body = CorporateLabResultListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan akun pasien.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: parameter tidak valid (`cursor` rusak, `limit` di luar 1-100, parameter tidak dikenal).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn corporate_lab_results(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<PageParams>, QueryRejection>,
) -> Response {
    let Query(p) = tri!(
        &state,
        cid,
        params.map_err(|_| LabResultError::Validation(vec![FieldError::new(
            "$query",
            "invalid_format",
            "Parameter tidak valid",
        )]))
    );
    let limit = tri!(&state, cid, svc::page_size(p.limit));
    let after = tri!(
        &state,
        cid,
        p.cursor.as_deref().map(svc::parse_cursor).transpose()
    );
    let page = tri!(
        &state,
        cid,
        svc::list_corporate(&ctx(&state), &principal, after, limit).await
    );
    let items = tri!(
        &state,
        cid,
        page.items
            .into_iter()
            .map(CorporateLabResultDto::from_view)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| LabResultError::Internal("dto"))
    );
    no_store(ApiSuccess(Success::page(items, page.meta).with_correlation_id(cid)).into_response())
}

/// Satu versi hasil lab milik akun pemanggil atau anggota keluarganya beserta nilai per pemeriksaan (TD-1100, US-902
/// AC1), termasuk hasil pemeriksaan korporat yang sudah dirilis ke akun ini sebagai peserta (US-1915). Membuka hasil
/// anggota keluarga dicatat E-05 sebelum nilai dikirim. Versi yang tidak ada, milik akun lain, atau hasil korporat yang
/// belum dirilis dijawab `404` yang sama (US-902 AC2, US-1915 AC2, KU-03); versi yang hanya PDF dijawab dengan `tests`
/// kosong. Dibatasi 30 per akun per menit (TD-1680): di atasnya `429` `1006` sebelum database dan DEK disentuh.
#[utoipa::path(
    get,
    path = "/patient/v1/lab-result-versions/{version_id}",
    tag = "lab-result",
    operation_id = "lab_result_version_get",
    security(("bearer" = [])),
    params(("version_id" = String, Path, description = "ID versi hasil lab (UUID).")),
    responses(
        (status = 200, description = "Versi hasil lab beserta nilainya.", body = LabResultVersionDetailEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan akun pasien.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: versi tidak ada, isinya sudah dimusnahkan, atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "1006: batas laju membuka nilai hasil per akun terlampaui (TD-1680).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (tanpa nilai).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn lab_result_version(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    // TD-1680: batas laju per akun dulu, sebelum database dan DEK (penolakan pertama per jendela ke security log).
    if let Verdict::Limited { first } = state
        .lab_result_values_limit()
        .check(principal.account_id())
    {
        if first {
            security::rate_limited(Some(principal.account_id()), svc::ROUTE_DETAIL);
        }
        return fail(&state, cid, LabResultError::RateLimited);
    }
    // ID yang bukan UUID = tidak ada (404, sama dengan milik orang lain, KU-03).
    let id = tri!(
        &state,
        cid,
        Uuid::parse_str(&raw).map_err(|_| LabResultError::NotFound)
    );
    let v = tri!(
        &state,
        cid,
        svc::version_detail(&ctx(&state), &principal, id).await
    );
    let dto = tri!(
        &state,
        cid,
        LabResultVersionDetailDto::from_view(v).map_err(|_| LabResultError::Internal("dto"))
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

/// URL unduh berumur pendek (5 menit) untuk PDF satu versi hasil lab milik akun pemanggil atau anggota keluarganya,
/// juga anggota keluarga yang sudah dihapus (US-902 AC1, KEPUTUSAN-2801), dan hasil pemeriksaan korporat yang sudah dirilis ke akun ini (US-1915). Setiap permintaan dicatat E-12 (dan E-05 bila hasil milik anggota keluarga) sebelum URL terbit.
/// Versi yang tidak ada, tanpa PDF, milik akun lain, atau hasil korporat yang belum dirilis dijawab `404` yang sama (US-902 AC2, US-1915 AC2, KU-03).
#[utoipa::path(
    post,
    path = "/patient/v1/lab-result-versions/{version_id}/download-url",
    tag = "lab-result",
    operation_id = "lab_result_version_download_url_create",
    security(("bearer" = [])),
    params(("version_id" = String, Path, description = "ID versi hasil lab (UUID).")),
    responses(
        (status = 200, description = "URL unduh berumur pendek.", body = LabResultDownloadEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan akun pasien.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: versi tidak ada, tanpa PDF, atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (tanpa URL).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn lab_result_download_url(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    // ID yang bukan UUID = tidak ada (404, sama dengan milik orang lain, KU-03).
    let id = tri!(
        &state,
        cid,
        Uuid::parse_str(&raw).map_err(|_| LabResultError::NotFound)
    );
    let v = tri!(
        &state,
        cid,
        svc::download_url(&ctx(&state), &principal, id).await
    );
    let dto = tri!(
        &state,
        cid,
        LabResultDownloadDto::from_view(v).map_err(|_| LabResultError::Internal("dto"))
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}
