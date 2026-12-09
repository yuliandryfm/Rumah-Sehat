//! Handler kelola anggota HR perusahaan (`/v1/corporate/members`, F1-T107; US-1904 AC2, AC5). Setiap rute
//! berkebijakan `Policy::corporate_hr` (HR perusahaan Aktif): token realm `korporat`, status akun, sesi, dan
//! keanggotaan aktif ditegakkan middleware `authz` sebelum handler; cakupan perusahaan
//! (`authz::CorporateScope`) selalu dari keanggotaan, tidak pernah dari permintaan. Setiap rute terdaftar di
//! harness isolasi `tests/corporate_isolation.rs` (H-18).
//!
//! F1-T107 sisa: `POST /v1/corporate/member-invitations` (undang HR lain, US-1904 AC2). Jawaban `202` seragam
//! dengan isi tetap tanpa ID, baik email baru maupun yang sudah dipakai (ADR-030 butir 7, P30-2,
//! KEPUTUSAN-329); daftar anggota menampilkan undangan yang diproses.
//!
//! CR-054 paket 2 (adendum ADR-028 2026-12-08, KEPUTUSAN-1587): undang, nonaktifkan, dan `PUT
//! /v1/corporate/members/{corporate_member_id}/role` (angkat/turunkan/mundur) berkebijakan
//! `Policy::corporate_super_admin` (HR biasa `403` `2003`); daftar anggota tetap untuk semua HR dan memuat peran.

use super::corporate_hr_service::{HrDeactivated, HrMemberView, HrRoleChanged};
use super::error::IdentityError;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{AccountStatus, CorporateMemberRole, CorporateScope, Policy, PolicyRouter};
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, Path, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::{Deserialize, Serialize};
use std::fmt;
use utoipa::ToSchema;
use utoipa_axum::routes;

/// Pola rute untuk security log (bukan URL berisi ID).
const DEACTIVATE_ROUTE: &str = "/v1/corporate/members/{corporate_member_id}/deactivate";
const INVITE_ROUTE: &str = "/v1/corporate/member-invitations";
const ROLE_ROUTE: &str = "/v1/corporate/members/{corporate_member_id}/role";

/// Semua HR perusahaan Aktif (US-1904 AC2; perusahaan Menunggu verifikasi/Ditolak hanya melihat status, US-1901
/// AC6): daftar anggota.
fn view_hr() -> Policy {
    Policy::corporate_hr()
}

/// Super Admin HR perusahaan Aktif (CR-054 P2, KEPUTUSAN-1587): undang, nonaktifkan, ubah peran.
fn manage_hr() -> Policy {
    Policy::corporate_super_admin()
}

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(view_hr(), routes!(list_members))
        .routes(manage_hr(), routes!(deactivate_member))
        .routes(manage_hr(), routes!(invite_member))
        .routes(manage_hr(), routes!(change_member_role))
}

/// Peran HR di dalam perusahaan (CR-054 P2).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum HrRoleDto {
    /// HR biasa: semua menu kerja dan Profil perusahaan baca-saja.
    Hr,
    /// Super Admin HR: juga mengundang dan menonaktifkan HR, mengubah peran, dan mengubah alamat/telepon kantor.
    SuperAdmin,
}

impl From<CorporateMemberRole> for HrRoleDto {
    fn from(r: CorporateMemberRole) -> Self {
        match r {
            CorporateMemberRole::Hr => Self::Hr,
            CorporateMemberRole::SuperAdmin => Self::SuperAdmin,
        }
    }
}

impl From<HrRoleDto> for CorporateMemberRole {
    fn from(r: HrRoleDto) -> Self {
        match r {
            HrRoleDto::Hr => Self::Hr,
            HrRoleDto::SuperAdmin => Self::SuperAdmin,
        }
    }
}

/// Status akun HR.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum HrStatusDto {
    /// Undangan belum diaktivasi (email aktivasi sudah dikirim).
    PendingActivation,
    /// Undangan diproses: pengguna HR belum dibuat dan email aktivasi belum dikirim (beberapa detik, ADR-030).
    InvitationProcessing,
    /// Aktif.
    Active,
    /// Nonaktif.
    Inactive,
}

impl From<AccountStatus> for HrStatusDto {
    fn from(s: AccountStatus) -> Self {
        match s {
            AccountStatus::PendingActivation => Self::PendingActivation,
            AccountStatus::Active => Self::Active,
            AccountStatus::Inactive => Self::Inactive,
        }
    }
}

/// Satu anggota HR perusahaan pemanggil.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HrMemberDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    corporate_member_id: String,
    #[schema(example = "hr@perusahaan.example")]
    email: String,
    #[schema(example = "HR Sintetis")]
    full_name: Option<String>,
    #[schema(example = "HR Manager")]
    job_title: Option<String>,
    status: HrStatusDto,
    /// Anggota ini adalah pemanggil (tidak dapat dinonaktifkan sendiri).
    is_self: bool,
    /// Peran di dalam perusahaan.
    role: HrRoleDto,
}

impl From<HrMemberView> for HrMemberDto {
    fn from(v: HrMemberView) -> Self {
        let status = if v.invitation_processing {
            HrStatusDto::InvitationProcessing
        } else {
            v.status.into()
        };
        Self {
            corporate_member_id: v.corporate_member_id.hyphenated().to_string(),
            email: v.email,
            full_name: v.full_name,
            job_title: v.job_title,
            status,
            is_self: v.is_self,
            role: v.role.into(),
        }
    }
}

/// Hasil penonaktifan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HrDeactivatedDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    corporate_member_id: String,
    status: HrStatusDto,
    /// Pengguna Keycloak sudah dinonaktifkan. `false` = akses backend sudah tertutup, sesi login Keycloak
    /// diakhiri kemudian.
    identity_provider_synced: bool,
}

impl From<HrDeactivated> for HrDeactivatedDto {
    fn from(v: HrDeactivated) -> Self {
        Self {
            corporate_member_id: v.corporate_member_id.hyphenated().to_string(),
            status: HrStatusDto::Inactive,
            identity_provider_synced: v.identity_provider_synced,
        }
    }
}

/// Undangan HR (US-1904 AC2).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct HrInvitationRequest {
    /// Email HR yang diundang (penerima tautan aktivasi: password dan TOTP, berlaku 24 jam, sekali pakai).
    #[schema(
        example = "hr.baru@perusahaan.example",
        min_length = 5,
        max_length = 254,
        pattern = "^[A-Za-z0-9!#$%&'*+/=?^_`{|}~.-]{1,64}@[A-Za-z0-9-]+(\\.[A-Za-z0-9-]+)+$"
    )]
    email: String,
    /// Jadikan Super Admin sejak undangan (CR-054 P2, Q2). Bawaan `false`.
    #[serde(default)]
    #[schema(default = false)]
    make_super_admin: bool,
}

impl fmt::Debug for HrInvitationRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HrInvitationRequest")
            .finish_non_exhaustive()
    }
}

/// Undangan diterima. Isi selalu sama, juga untuk email yang sudah terdaftar (anti-enumerasi).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HrInvitationAcceptedDto {
    /// Selalu `processing`: pengguna dibuat dan email dikirim beberapa saat kemudian; pantau di daftar anggota.
    #[schema(example = "processing")]
    status: &'static str,
}

envelope_schema!(
    /// Bentuk dokumentasi respons undangan HR.
    HrInvitationAcceptedEnvelope {
        data: HrInvitationAcceptedDto,
        accepted
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons daftar anggota HR.
    HrMembersEnvelope {
        items: HrMemberDto,
        HrMembersData
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons penonaktifan.
    HrDeactivatedEnvelope {
        data: HrDeactivatedDto
    }
);

/// Perubahan peran HR (CR-054 P2).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct HrRoleChangeRequest {
    /// Peran baru. `hr` atas diri sendiri = mundur dari Super Admin (ditolak bila Super Admin aktif terakhir).
    role: HrRoleDto,
}

/// Hasil perubahan peran.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HrRoleChangedDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    corporate_member_id: String,
    role: HrRoleDto,
}

impl From<HrRoleChanged> for HrRoleChangedDto {
    fn from(v: HrRoleChanged) -> Self {
        Self {
            corporate_member_id: v.corporate_member_id.hyphenated().to_string(),
            role: v.role.into(),
        }
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons perubahan peran.
    HrRoleChangedEnvelope {
        data: HrRoleChangedDto
    }
);

fn fail(state: &AppState, cid: CorrelationId, e: IdentityError) -> Response {
    if matches!(e, IdentityError::Database | IdentityError::Audit) {
        tracing::error!(error = e.code(), "corporate_hr_request_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

/// Respons berisi email rekan kerja tidak disimpan cache mana pun.
fn ok<T: Serialize>(cid: CorrelationId, d: T) -> Response {
    let mut r = ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response();
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Daftar tanpa paginasi.
fn list<T: Serialize>(cid: CorrelationId, d: Vec<T>) -> Response {
    let mut r = ApiSuccess(Success::list(d).with_correlation_id(cid)).into_response();
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Anggota HR perusahaan pemanggil, termasuk undangan yang belum diaktivasi (US-1904 AC2).
#[utoipa::path(
    get,
    path = "/v1/corporate/members",
    tag = "corporate-hr",
    operation_id = "corporate_member_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Anggota HR perusahaan pemanggil.", body = HrMembersEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_members(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
) -> Response {
    match state.corporate_hr().list_members(&scope).await {
        Ok(v) => list(
            cid,
            v.into_iter().map(HrMemberDto::from).collect::<Vec<_>>(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// Menonaktifkan HR lain di perusahaan pemanggil (US-1904 AC2, AC5): keanggotaan dicabut dan akun
/// nonaktif; permintaan berikutnya HR itu langsung ditolak.
#[utoipa::path(
    post,
    path = "/v1/corporate/members/{corporate_member_id}/deactivate",
    tag = "corporate-hr",
    operation_id = "corporate_member_deactivate",
    security(("bearer" = [])),
    params(("corporate_member_id" = String, Path, description = "ID keanggotaan HR (UUID).")),
    responses(
        (status = 200, description = "Dinonaktifkan.", body = HrDeactivatedEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut (termasuk pemanggil yang baru saja dinonaktifkan HR lain).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak), atau pemanggil bukan Super Admin HR (`2003`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Keanggotaan tidak ada, sudah dicabut, atau milik perusahaan lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3101: HR menonaktifkan dirinya sendiri. 3105: HR aktif terakhir perusahaan. 3134: Super Admin HR aktif terakhir. 3005: akun sudah nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn deactivate_member(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
) -> Response {
    // ID bukan UUID = tidak ada (404).
    let Ok(id) = Uuid::parse_str(&raw) else {
        return fail(&state, cid, IdentityError::NotFound);
    };
    match state
        .corporate_hr()
        .deactivate_member(&scope, DEACTIVATE_ROUTE, id)
        .await
    {
        Ok(v) => ok(cid, HrDeactivatedDto::from(v)),
        Err(e) => fail(&state, cid, e),
    }
}

fn body_error(e: &JsonRejection) -> IdentityError {
    match e {
        e if crate::http_support::json_body_too_large(e) => IdentityError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => IdentityError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => IdentityError::Invalid(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => IdentityError::BadRequest,
    }
}

/// Mengundang HR lain ke perusahaan pemanggil (US-1904 AC2). Akun baru terikat ke perusahaan pemanggil;
/// tautan aktivasi (password dan TOTP) berlaku 24 jam dan sekali pakai. Jawaban sama untuk email baru dan email
/// yang sudah terdaftar.
#[utoipa::path(
    post,
    path = "/v1/corporate/member-invitations",
    tag = "corporate-hr",
    operation_id = "corporate_member_invite",
    security(("bearer" = [])),
    request_body(content = HrInvitationRequest, content_type = "application/json"),
    responses(
        (status = 202, description = "Undangan diterima untuk diproses.", body = HrInvitationAcceptedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut (termasuk pemanggil yang baru saja dinonaktifkan HR lain).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak), atau pemanggil bukan Super Admin HR (`2003`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Email tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn invite_member(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    body: Result<Json<HrInvitationRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    match state
        .corporate_hr()
        .invite_member(&scope, INVITE_ROUTE, &req.email, req.make_super_admin)
        .await
    {
        Ok(()) => {
            let mut r = ApiSuccess(
                Success::accepted(HrInvitationAcceptedDto {
                    status: "processing",
                })
                .with_correlation_id(cid),
            )
            .into_response();
            r.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            r
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengubah peran HR di perusahaan pemanggil (CR-054 P2): angkat menjadi Super Admin, turunkan menjadi HR, atau mundur
/// (peran `hr` atas diri sendiri). Super Admin aktif terakhir tidak dapat diturunkan. Berlaku pada permintaan berikutnya
/// HR itu.
#[utoipa::path(
    put,
    path = "/v1/corporate/members/{corporate_member_id}/role",
    tag = "corporate-hr",
    operation_id = "corporate_member_role_change",
    security(("bearer" = [])),
    params(("corporate_member_id" = String, Path, description = "ID keanggotaan HR (UUID).")),
    request_body(content = HrRoleChangeRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Peran diubah.", body = HrRoleChangedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif, atau pemanggil bukan Super Admin HR (`2003`, termasuk yang baru saja diturunkan Super Admin lain).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Keanggotaan tidak ada, sudah dicabut, atau milik perusahaan lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3134: Super Admin HR aktif terakhir. 3005: akun sasaran sudah nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Peran tidak dikenal, atau sama dengan peran yang sudah dipegang (`role`/`no_change`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn change_member_role(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
    body: Result<Json<HrRoleChangeRequest>, JsonRejection>,
) -> Response {
    // ID bukan UUID = tidak ada (404).
    let Ok(id) = Uuid::parse_str(&raw) else {
        return fail(&state, cid, IdentityError::NotFound);
    };
    // Kepemilikan sebelum badan dibaca: objek perusahaan lain selalu 404 (H-18).
    if let Err(e) = state
        .corporate_hr()
        .ensure_member_visible(&scope, ROLE_ROUTE, id)
        .await
    {
        return fail(&state, cid, e);
    }
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    match state
        .corporate_hr()
        .change_member_role(&scope, ROLE_ROUTE, id, req.role.into())
        .await
    {
        Ok(v) => ok(cid, HrRoleChangedDto::from(v)),
        Err(e) => fail(&state, cid, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: CR-054 P2 (KEPUTUSAN-1587): daftar untuk semua HR; undang, nonaktifkan, ubah peran hanya Super Admin
    #[test]
    fn route_constants_match_registered_paths_and_policies() {
        let router = router();
        let entries: Vec<_> = router.registry().iter().collect();
        assert_eq!(entries.len(), 4);
        for ((_, path), policy) in entries {
            assert!(path.starts_with("/v1/corporate/"), "{path}");
            let expected = if path == "/v1/corporate/members" {
                Policy::corporate_hr()
            } else {
                assert!(
                    [DEACTIVATE_ROUTE, INVITE_ROUTE, ROLE_ROUTE].contains(&path.as_str()),
                    "{path}"
                );
                Policy::corporate_super_admin()
            };
            assert_eq!(policy, &expected, "{path}");
        }
    }

    #[test]
    fn invitation_defaults_to_regular_hr_and_role_request_is_closed() {
        let r: HrInvitationRequest = serde_json::from_str(r#"{"email":"a@b.example"}"#).unwrap();
        assert!(!r.make_super_admin);
        let r: HrInvitationRequest =
            serde_json::from_str(r#"{"email":"a@b.example","make_super_admin":true}"#).unwrap();
        assert!(r.make_super_admin);
        let r: HrRoleChangeRequest = serde_json::from_str(r#"{"role":"super_admin"}"#).unwrap();
        assert_eq!(r.role, HrRoleDto::SuperAdmin);
        assert!(serde_json::from_str::<HrRoleChangeRequest>(r#"{"role":"admin"}"#).is_err());
        assert!(serde_json::from_str::<HrRoleChangeRequest>(r#"{"role":"hr","x":1}"#).is_err());
    }
}
