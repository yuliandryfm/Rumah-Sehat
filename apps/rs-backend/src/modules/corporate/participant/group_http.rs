//! Handler grup peserta perusahaan untuk HR (CR-051 P3, US-1919): `GET`/`POST /v1/corporate/participant-groups`,
//! `GET`/`PUT /v1/corporate/participant-groups/{corporate_participant_group_id}`, `POST .../delete`,
//! `GET`/`POST .../members`, dan `POST .../members/remove`. Kebijakan `policy::hr_participant_groups` (HR perusahaan
//! Aktif; perusahaan Menunggu verifikasi/Ditolak `403`, Nonaktif `401`, token realm lain `401`, oleh middleware;
//! US-1919 AC11). Perusahaan selalu dari keanggotaan sesi. ID grup bukan UUID, tidak ada, sudah dihapus, atau milik
//! perusahaan lain = `404` `3001`; kepemilikan diperiksa sebelum badan permintaan dibaca. Semua rute terdaftar di
//! harness isolasi `tests/corporate_isolation.rs` (H-18). Semua respons `no-store`.

use super::dto::{CorporateParticipantListEnvelope, CorporateParticipantSummaryDto};
use super::group_dto::{
    CorporateParticipantGroupCreateRequest, CorporateParticipantGroupCreatedEnvelope,
    CorporateParticipantGroupDeleteRequest, CorporateParticipantGroupDeletedDto,
    CorporateParticipantGroupDeletedEnvelope, CorporateParticipantGroupDto,
    CorporateParticipantGroupEnvelope, CorporateParticipantGroupListEnvelope,
    CorporateParticipantGroupListParams, CorporateParticipantGroupMemberListParams,
    CorporateParticipantGroupMembersChangedDto, CorporateParticipantGroupMembersChangedEnvelope,
    CorporateParticipantGroupMembersRequest, CorporateParticipantGroupRenameRequest,
};
use super::group_service::{self as service, GroupCreated, Membership};
use super::http::{body_error, fail, no_store, ok};
use crate::app::AppState;
use crate::http_support::ApiSuccess;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::ErrorEnvelope;
use authz::{CorporateScope, PolicyRouter};
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use envelope::{FieldError, Success};
use foundation::CorrelationId;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(
            policy::hr_participant_groups(),
            routes!(list_groups, create_group),
        )
        .routes(
            policy::hr_participant_groups(),
            routes!(get_group, rename_group),
        )
        .routes(policy::hr_participant_groups(), routes!(delete_group))
        .routes(
            policy::hr_participant_groups(),
            routes!(list_members, add_members),
        )
        .routes(policy::hr_participant_groups(), routes!(remove_members))
}

fn query_error() -> CorporateError {
    CorporateError::Validation(vec![FieldError::new(
        "$query",
        "invalid_format",
        "Parameter tidak valid",
    )])
}

/// Daftar grup peserta perusahaan Anda dengan jumlah anggota aktif, urut nama (US-1919 AC1).
#[utoipa::path(
    get,
    path = "/v1/corporate/participant-groups",
    tag = "corporate-participant-groups",
    operation_id = "corporate_participant_group_list",
    security(("bearer" = [])),
    params(CorporateParticipantGroupListParams),
    responses(
        (status = 200, description = "Daftar grup perusahaan Anda.", body = CorporateParticipantGroupListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (cursor atau limit).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_groups(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    params: Result<Query<CorporateParticipantGroupListParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(p) = params.map_err(|_| query_error())?;
        service::list(state.pool(), &scope, p.cursor.as_deref(), p.limit).await
    }
    .await;
    match r {
        Ok((rows, meta)) => {
            let d = rows
                .into_iter()
                .map(CorporateParticipantGroupDto::from_row)
                .collect::<Result<Vec<_>, _>>();
            match d {
                Ok(d) => no_store(
                    ApiSuccess(Success::page(d, meta).with_correlation_id(cid)).into_response(),
                ),
                Err(e) => fail(&state, cid, e),
            }
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Buat grup peserta (US-1919 AC2, AC3). Kiriman ulang dengan `corporate_participant_group_id` dan nama sama
/// mengembalikan grup yang sama (`200`, KU-05).
#[utoipa::path(
    post,
    path = "/v1/corporate/participant-groups",
    tag = "corporate-participant-groups",
    operation_id = "corporate_participant_group_create",
    security(("bearer" = [])),
    request_body(content = CorporateParticipantGroupCreateRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Grup dibuat.", body = CorporateParticipantGroupCreatedEnvelope, content_type = "application/json"),
        (status = 200, description = "Kiriman ulang: grup yang sudah dibuat dengan ID ini.", body = CorporateParticipantGroupEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3128: nama grup sudah dipakai grup lain di perusahaan Anda (galat field `name`). 3006: ID grup sudah dipakai dengan isian berbeda.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (per field) atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn create_group(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    body: Result<Json<CorporateParticipantGroupCreateRequest>, JsonRejection>,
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
            &req.corporate_participant_group_id,
            &req.name,
        )
        .await?;
        Ok::<_, CorporateError>(match created {
            GroupCreated::New(row) => (true, CorporateParticipantGroupDto::from_row(row)?),
            GroupCreated::Replayed(row) => (false, CorporateParticipantGroupDto::from_row(row)?),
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

/// Detail satu grup peserta perusahaan Anda (nama, versi, jumlah anggota aktif).
#[utoipa::path(
    get,
    path = "/v1/corporate/participant-groups/{corporate_participant_group_id}",
    tag = "corporate-participant-groups",
    operation_id = "corporate_participant_group_get",
    security(("bearer" = [])),
    params(("corporate_participant_group_id" = String, Path, description = "ID grup (UUID).")),
    responses(
        (status = 200, description = "Detail grup.", body = CorporateParticipantGroupEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Grup tidak ditemukan atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn get_group(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = service::authorize(state.pool(), &scope, service::DETAIL_ROUTE, &raw).await?;
        let row = service::detail(state.pool(), &scope, id).await?;
        CorporateParticipantGroupDto::from_row(row)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Ganti nama grup (US-1919 AC3, AC4). Kirim `version` dari detail atau daftar.
#[utoipa::path(
    put,
    path = "/v1/corporate/participant-groups/{corporate_participant_group_id}",
    tag = "corporate-participant-groups",
    operation_id = "corporate_participant_group_rename",
    security(("bearer" = [])),
    params(("corporate_participant_group_id" = String, Path, description = "ID grup (UUID).")),
    request_body(content = CorporateParticipantGroupRenameRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Grup sesudah diganti nama (nama sama = versi tersimpan).", body = CorporateParticipantGroupEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Grup tidak ditemukan atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3129: grup sudah diubah sejak dibuka; muat ulang. 3128: nama grup sudah dipakai grup lain di perusahaan Anda (galat field `name`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Nama tidak valid atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn rename_group(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
    body: Result<Json<CorporateParticipantGroupRenameRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let id = service::authorize(state.pool(), &scope, service::DETAIL_ROUTE, &raw).await?;
        let Json(req) = body.map_err(|e| body_error(&e))?;
        let row = service::rename(
            state.pool(),
            state.clock(),
            &scope,
            id,
            req.version,
            &req.name,
        )
        .await?;
        CorporateParticipantGroupDto::from_row(row)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Hapus grup dengan alasan wajib (US-1919 AC7, soft delete). Keanggotaannya berakhir; pesertanya tidak terhapus dan
/// pesanan terkonfirmasi tidak berubah. Dicatat E-16.
#[utoipa::path(
    post,
    path = "/v1/corporate/participant-groups/{corporate_participant_group_id}/delete",
    tag = "corporate-participant-groups",
    operation_id = "corporate_participant_group_delete",
    security(("bearer" = [])),
    params(("corporate_participant_group_id" = String, Path, description = "ID grup (UUID).")),
    request_body(content = CorporateParticipantGroupDeleteRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Grup dihapus (soft delete).", body = CorporateParticipantGroupDeletedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Grup tidak ditemukan atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan wajib diisi (1-500 karakter tanpa karakter kontrol) atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn delete_group(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
    body: Result<Json<CorporateParticipantGroupDeleteRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let id = service::authorize(state.pool(), &scope, service::DELETE_ROUTE, &raw).await?;
        let Json(req) = body.map_err(|e| body_error(&e))?;
        let deleted_at =
            service::delete(state.pool(), state.clock(), &scope, id, &req.delete_reason).await?;
        CorporateParticipantGroupDeletedDto::new(id, deleted_at)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Anggota aktif grup, urut nama, dengan pencarian dan halaman seperti daftar peserta (US-1919 AC8). Kontak tersamar.
#[utoipa::path(
    get,
    path = "/v1/corporate/participant-groups/{corporate_participant_group_id}/members",
    tag = "corporate-participant-groups",
    operation_id = "corporate_participant_group_member_list",
    security(("bearer" = [])),
    params(
        ("corporate_participant_group_id" = String, Path, description = "ID grup (UUID)."),
        CorporateParticipantGroupMemberListParams
    ),
    responses(
        (status = 200, description = "Anggota grup.", body = CorporateParticipantListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Grup tidak ditemukan atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (q, cursor, atau limit).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_members(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
    params: Result<Query<CorporateParticipantGroupMemberListParams>, QueryRejection>,
) -> Response {
    let r = async {
        let id = service::authorize(state.pool(), &scope, service::MEMBERS_ROUTE, &raw).await?;
        let Query(p) = params.map_err(|_| query_error())?;
        service::members(
            state.pool(),
            &scope,
            id,
            p.q.as_deref(),
            p.cursor.as_deref(),
            p.limit,
        )
        .await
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

async fn change_members(
    state: &AppState,
    scope: &CorporateScope,
    route: &'static str,
    raw: &str,
    body: Result<Json<CorporateParticipantGroupMembersRequest>, JsonRejection>,
    direction: Membership,
) -> Result<CorporateParticipantGroupMembersChangedDto, CorporateError> {
    let id = service::authorize(state.pool(), scope, route, raw).await?;
    let Json(req) = body.map_err(|e| body_error(&e))?;
    let c = service::change_members(
        state.pool(),
        state.clock(),
        scope,
        id,
        &req.corporate_participant_ids,
        direction,
    )
    .await?;
    Ok(CorporateParticipantGroupMembersChangedDto::new(id, &c))
}

/// Tambah peserta ke grup (US-1919 AC5; paling banyak 500 ID per kiriman). Yang sudah menjadi anggota tidak
/// digandakan; peserta boleh menjadi anggota lebih dari satu grup. Dicatat E-18 (jumlah saja).
#[utoipa::path(
    post,
    path = "/v1/corporate/participant-groups/{corporate_participant_group_id}/members",
    tag = "corporate-participant-groups",
    operation_id = "corporate_participant_group_members_add",
    security(("bearer" = [])),
    params(("corporate_participant_group_id" = String, Path, description = "ID grup (UUID).")),
    request_body(content = CorporateParticipantGroupMembersRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Anggota ditambahkan (yang sudah anggota dilewati).", body = CorporateParticipantGroupMembersChangedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Grup, atau salah satu peserta, tidak ditemukan, sudah dihapus, atau milik perusahaan lain; tanpa perubahan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Daftar ID kosong, lebih dari 500, berisi bukan UUID, atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn add_members(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
    body: Result<Json<CorporateParticipantGroupMembersRequest>, JsonRejection>,
) -> Response {
    match change_members(
        &state,
        &scope,
        service::MEMBERS_ROUTE,
        &raw,
        body,
        Membership::Add,
    )
    .await
    {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Keluarkan peserta dari grup (US-1919 AC6; paling banyak 500 ID per kiriman). Peserta tetap ada di daftar peserta
/// dan di grup lain; yang bukan anggota dilewati. Dicatat E-18 (jumlah saja).
#[utoipa::path(
    post,
    path = "/v1/corporate/participant-groups/{corporate_participant_group_id}/members/remove",
    tag = "corporate-participant-groups",
    operation_id = "corporate_participant_group_members_remove",
    security(("bearer" = [])),
    params(("corporate_participant_group_id" = String, Path, description = "ID grup (UUID).")),
    request_body(content = CorporateParticipantGroupMembersRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Anggota dikeluarkan (yang bukan anggota dilewati).", body = CorporateParticipantGroupMembersChangedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Grup, atau salah satu peserta, tidak ditemukan, sudah dihapus, atau milik perusahaan lain; tanpa perubahan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Daftar ID kosong, lebih dari 500, berisi bukan UUID, atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn remove_members(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
    body: Result<Json<CorporateParticipantGroupMembersRequest>, JsonRejection>,
) -> Response {
    match change_members(
        &state,
        &scope,
        service::MEMBERS_REMOVE_ROUTE,
        &raw,
        body,
        Membership::Remove,
    )
    .await
    {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}
