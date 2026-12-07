//! Handler peserta perusahaan untuk HR (CR-051 US-1918): `GET`/`POST /v1/corporate/participants`,
//! `GET`/`PUT /v1/corporate/participants/{corporate_participant_id}`, dan
//! `POST /v1/corporate/participants/{corporate_participant_id}/delete`. Kebijakan `policy::hr_participants` (HR
//! perusahaan Aktif; perusahaan Menunggu verifikasi/Ditolak `403`, Nonaktif `401` `2004`, token realm lain `401`, oleh
//! middleware; US-1918 AC12). Perusahaan selalu dari keanggotaan sesi. ID bukan UUID, tidak ada, sudah dihapus, atau
//! milik perusahaan lain = `404` `3001`; kepemilikan diperiksa sebelum badan permintaan dibaca. Semua rute terdaftar
//! di harness isolasi `tests/corporate_isolation.rs` (H-18). Semua respons `no-store` (data pribadi).

use super::dto::{
    CorporateParticipantCreateRequest, CorporateParticipantCreatedEnvelope,
    CorporateParticipantDeleteRequest, CorporateParticipantDeletedDto,
    CorporateParticipantDeletedEnvelope, CorporateParticipantDto, CorporateParticipantEnvelope,
    CorporateParticipantListEnvelope, CorporateParticipantListParams,
    CorporateParticipantSummaryDto, CorporateParticipantUpdateRequest,
};
use super::service::{self, Created, ListInput};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::ErrorEnvelope;
use authz::{CorporateScope, PolicyRouter};
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(
            policy::hr_participants(),
            routes!(list_participants, create_participant),
        )
        .routes(
            policy::hr_participants(),
            routes!(get_participant, update_participant),
        )
        .routes(policy::hr_participants(), routes!(delete_participant))
}

pub(super) fn body_error(e: &JsonRejection) -> CorporateError {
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

pub(super) fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

pub(super) fn fail(state: &AppState, cid: CorrelationId, e: CorporateError) -> Response {
    if let CorporateError::Internal(what) = &e {
        tracing::error!(error = *what, "corporate_participant_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

pub(super) fn ok<T: serde::Serialize>(cid: CorrelationId, d: T) -> Response {
    no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response())
}

/// Daftar peserta perusahaan Anda, urut nama (US-1918 AC1, AC2). Kontak tersamar; kontak lengkap hanya di detail.
#[utoipa::path(
    get,
    path = "/v1/corporate/participants",
    tag = "corporate-participants",
    operation_id = "corporate_participant_list",
    security(("bearer" = [])),
    params(CorporateParticipantListParams),
    responses(
        (status = 200, description = "Daftar peserta perusahaan Anda.", body = CorporateParticipantListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Grup (`group_id`) tidak ditemukan, sudah dihapus, atau milik perusahaan lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (q, group_id, ungrouped, cursor, atau limit).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_participants(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    params: Result<Query<CorporateParticipantListParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(p) = params.map_err(|_| {
            CorporateError::Validation(vec![FieldError::new(
                "$query",
                "invalid_format",
                "Parameter tidak valid",
            )])
        })?;
        let input = ListInput {
            q: p.q.as_deref(),
            group_id: p.group_id.as_deref(),
            ungrouped: p.ungrouped,
            cursor: p.cursor.as_deref(),
            limit: p.limit,
        };
        service::list(state.pool(), &scope, &input).await
    }
    .await;
    match r {
        Ok((items, meta)) => {
            let d: Vec<_> = items
                .into_iter()
                .map(CorporateParticipantSummaryDto::from_item)
                .collect();
            no_store(ApiSuccess(Success::page(d, meta).with_correlation_id(cid)).into_response())
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Tambah peserta (US-1918 AC3-AC6), opsional langsung menjadi anggota grup `group_ids`. Kiriman ulang dengan
/// `corporate_participant_id` dan isian sama mengembalikan peserta yang sama (`200`, KU-05).
#[utoipa::path(
    post,
    path = "/v1/corporate/participants",
    tag = "corporate-participants",
    operation_id = "corporate_participant_create",
    security(("bearer" = [])),
    request_body(content = CorporateParticipantCreateRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Peserta dibuat.", body = CorporateParticipantCreatedEnvelope, content_type = "application/json"),
        (status = 200, description = "Kiriman ulang: peserta yang sudah dibuat dengan ID ini.", body = CorporateParticipantEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Salah satu grup (`group_ids`) tidak ditemukan, sudah dihapus, atau milik perusahaan lain; peserta tidak dibuat.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3126: email, nomor HP, atau nomor induk karyawan sudah dipakai peserta lain di perusahaan Anda (galat per field). 3006: ID peserta sudah dipakai dengan isian berbeda.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (per field), NIK diisi, atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn create_participant(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    body: Result<Json<CorporateParticipantCreateRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let created = service::create(
            state.pool(),
            state.clock(),
            &scope,
            &req.corporate_participant_id,
            &req.raw(),
            req.group_ids.as_deref(),
        )
        .await?;
        Ok::<_, CorporateError>(match created {
            Created::New(v) => (true, CorporateParticipantDto::from_view(v)?),
            Created::Replayed(v) => (false, CorporateParticipantDto::from_view(v)?),
        })
    }
    .await;
    match r {
        Ok((true, d)) => {
            no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response())
        }
        Ok((false, d)) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Detail satu peserta perusahaan Anda dengan kontak lengkap (US-1918 AC7). Pembukaan dicatat (E-05).
#[utoipa::path(
    get,
    path = "/v1/corporate/participants/{corporate_participant_id}",
    tag = "corporate-participants",
    operation_id = "corporate_participant_get",
    security(("bearer" = [])),
    params(("corporate_participant_id" = String, Path, description = "ID peserta (UUID).")),
    responses(
        (status = 200, description = "Detail peserta.", body = CorporateParticipantEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Peserta tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn get_participant(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CorporateError::NotFound)?;
        let v = service::detail(state.pool(), state.clock(), &scope, id).await?;
        CorporateParticipantDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Ubah data peserta (US-1918 AC3-AC6, AC8, AC9). Kirim seluruh isian dan `version` dari detail.
#[utoipa::path(
    put,
    path = "/v1/corporate/participants/{corporate_participant_id}",
    tag = "corporate-participants",
    operation_id = "corporate_participant_update",
    security(("bearer" = [])),
    params(("corporate_participant_id" = String, Path, description = "ID peserta (UUID).")),
    request_body(content = CorporateParticipantUpdateRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Peserta sesudah diubah (tanpa perubahan data = versi tersimpan).", body = CorporateParticipantEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Peserta tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3127: data peserta sudah diubah sejak dibuka; muat ulang. 3126: email, nomor HP, atau nomor induk karyawan sudah dipakai peserta lain di perusahaan Anda (galat per field).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (per field), NIK diisi, atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn update_participant(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
    body: Result<Json<CorporateParticipantUpdateRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let id = service::authorize(state.pool(), &scope, service::DETAIL_ROUTE, &raw).await?;
        let Json(req) = body.map_err(|e| body_error(&e))?;
        let v = service::update(
            state.pool(),
            state.clock(),
            &scope,
            id,
            req.version,
            &req.raw(),
        )
        .await?;
        CorporateParticipantDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Hapus peserta dengan alasan wajib (US-1918 AC10, soft delete). Peserta hilang dari daftar dan keluar dari semua
/// grup; datanya disimpan sesuai retensi. Dicatat E-16.
#[utoipa::path(
    post,
    path = "/v1/corporate/participants/{corporate_participant_id}/delete",
    tag = "corporate-participants",
    operation_id = "corporate_participant_delete",
    security(("bearer" = [])),
    params(("corporate_participant_id" = String, Path, description = "ID peserta (UUID).")),
    request_body(content = CorporateParticipantDeleteRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Peserta dihapus (soft delete).", body = CorporateParticipantDeletedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Peserta tidak ditemukan atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan wajib diisi (1-500 karakter tanpa karakter kontrol) atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn delete_participant(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
    body: Result<Json<CorporateParticipantDeleteRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let id = service::authorize(state.pool(), &scope, service::DELETE_ROUTE, &raw).await?;
        let Json(req) = body.map_err(|e| body_error(&e))?;
        let deleted_at =
            service::delete(state.pool(), state.clock(), &scope, id, &req.delete_reason).await?;
        CorporateParticipantDeletedDto::new(id, deleted_at)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}
