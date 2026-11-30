//! Handler kelola akun admin Ruang Sehat (`/backoffice/v1/admin-accounts`, F1-T67; US-208 AC1–AC3, AC6, AC7).
//! Setiap rute berkebijakan Super Admin (`policy::manage_admins`); token, status akun, sesi, dan sub-peran
//! ditegakkan middleware `authz` sebelum handler, lalu use case membaca ulang hak Super Admin dari database di
//! dalam transaksi berkunci (M-13). Handler hanya mengurai DTO, memanggil satu fungsi use case, dan memetakan
//! hasil ke envelope ADR-023.
//!
//! Cakupan: daftar akun dan ganti sub-peran. Pembuatan akun dan penonaktifan lewat HTTP menunggu langkah 5
//! ADR-030 (TD-26: `api` tidak boleh memegang klien `manage-users`); `AdminAccounts` untuk `api` dipasang
//! dengan `IdpNotConfigured`. NIK staf (Verifikator, US-201 AC8) hanya diterima di badan permintaan, dibungkus
//! `Sensitive`, tidak masuk `Debug`, log, atau audit (E-11 hanya mencatat nama field).

use super::admin_service::{AdminAccounts, AdminActor, AdminListRow};
use super::error::IdentityError;
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::ErrorEnvelope;
use audit::{AuditContext, Source, SourceComponent};
use authz::{AccountStatus, AdminSubRole, PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, Path, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Sensitive, Uuid};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;
use utoipa::ToSchema;
use utoipa_axum::routes;

/// Pola rute untuk log (bukan URL berisi ID).
const SUB_ROLES_ROUTE: &str = "/backoffice/v1/admin-accounts/{account_id}/sub-roles";

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::manage_admins(), routes!(list_admin_accounts))
        .routes(policy::manage_admins(), routes!(change_sub_roles))
}

/// Sub-peran admin Ruang Sehat (PRD §3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum SubRoleDto {
    /// Super Admin.
    SuperAdmin,
    /// Verifikator.
    Verifier,
    /// Layanan Pelanggan.
    CustomerService,
    /// Keuangan.
    Finance,
    /// Konten.
    Content,
    /// Auditor.
    Auditor,
    /// Petugas PDP.
    PrivacyOfficer,
}

impl From<AdminSubRole> for SubRoleDto {
    fn from(r: AdminSubRole) -> Self {
        match r {
            AdminSubRole::SuperAdmin => Self::SuperAdmin,
            AdminSubRole::Verifier => Self::Verifier,
            AdminSubRole::CustomerService => Self::CustomerService,
            AdminSubRole::Finance => Self::Finance,
            AdminSubRole::Content => Self::Content,
            AdminSubRole::Auditor => Self::Auditor,
            AdminSubRole::PrivacyOfficer => Self::PrivacyOfficer,
        }
    }
}

impl From<SubRoleDto> for AdminSubRole {
    fn from(r: SubRoleDto) -> Self {
        match r {
            SubRoleDto::SuperAdmin => Self::SuperAdmin,
            SubRoleDto::Verifier => Self::Verifier,
            SubRoleDto::CustomerService => Self::CustomerService,
            SubRoleDto::Finance => Self::Finance,
            SubRoleDto::Content => Self::Content,
            SubRoleDto::Auditor => Self::Auditor,
            SubRoleDto::PrivacyOfficer => Self::PrivacyOfficer,
        }
    }
}

/// Status akun admin.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum AdminStatusDto {
    /// Menunggu aktivasi (undangan belum dipakai).
    PendingActivation,
    /// Aktif.
    Active,
    /// Nonaktif.
    Inactive,
}

impl From<AccountStatus> for AdminStatusDto {
    fn from(s: AccountStatus) -> Self {
        match s {
            AccountStatus::PendingActivation => Self::PendingActivation,
            AccountStatus::Active => Self::Active,
            AccountStatus::Inactive => Self::Inactive,
        }
    }
}

/// Satu akun admin Ruang Sehat.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AdminAccountDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    account_id: String,
    #[schema(example = "staf.sintetis@ruangsehat.example")]
    email: String,
    #[schema(example = "Staf Sintetis")]
    full_name: String,
    status: AdminStatusDto,
    /// Sub-peran aktif, urut menurut urutan sub-peran PRD §3.1 (Super Admin lebih dulu).
    sub_roles: Vec<SubRoleDto>,
    /// Akun ini adalah pemanggil (sub-perannya tidak dapat diubah sendiri, AC3).
    is_self: bool,
}

fn account_dto(r: AdminListRow, caller: Uuid) -> AdminAccountDto {
    AdminAccountDto {
        account_id: r.id.hyphenated().to_string(),
        email: r.email,
        full_name: r.full_name,
        status: r.status.into(),
        sub_roles: r.sub_roles.into_iter().map(SubRoleDto::from).collect(),
        is_self: r.id == caller,
    }
}

/// Permintaan ganti sub-peran: daftar sub-peran yang diinginkan menggantikan yang dipegang sekarang.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ChangeSubRolesRequest {
    /// Seluruh sub-peran yang diinginkan (minimal satu). Auditor tidak boleh digabung dengan sub-peran lain
    /// (pemisahan tugas, AC6).
    #[schema(min_items = 1, max_items = 7)]
    sub_roles: Vec<SubRoleDto>,
    /// NIK staf 16 digit; wajib hanya bila Verifikator baru diberikan (US-201 AC8). Hanya blind index yang
    /// disimpan; nilainya tidak pernah dicatat.
    #[schema(
        example = "3201010101010001",
        min_length = 16,
        max_length = 16,
        pattern = "^[0-9]{16}$"
    )]
    staff_nik: Option<String>,
}

impl fmt::Debug for ChangeSubRolesRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChangeSubRolesRequest")
            .finish_non_exhaustive()
    }
}

/// Hasil ganti sub-peran.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct SubRolesChangedDto {
    account_id: String,
    /// Sub-peran yang baru diberikan.
    granted: Vec<SubRoleDto>,
    /// Sub-peran yang dicabut.
    revoked: Vec<SubRoleDto>,
}

/// Bentuk dokumentasi respons daftar akun admin.
#[derive(ToSchema)]
#[allow(dead_code)] // hanya untuk pembangkitan skema
pub(super) struct AdminAccountsEnvelope {
    #[schema(example = "2000000")]
    response_code: String,
    #[schema(example = "Berhasil")]
    response_description: String,
    data: Vec<AdminAccountDto>,
    #[schema(nullable = false)]
    correlation_id: Option<String>,
}

/// Bentuk dokumentasi respons ganti sub-peran.
#[derive(ToSchema)]
#[allow(dead_code)] // hanya untuk pembangkitan skema
pub(super) struct SubRolesChangedEnvelope {
    #[schema(example = "2000000")]
    response_code: String,
    #[schema(example = "Berhasil")]
    response_description: String,
    data: SubRolesChangedDto,
    #[schema(nullable = false)]
    correlation_id: Option<String>,
}

fn fail(state: &AppState, cid: CorrelationId, e: IdentityError) -> Response {
    if matches!(e, IdentityError::Database | IdentityError::Audit) {
        tracing::error!(error = e.code(), "admin_accounts_request_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

/// Daftar akun dan sub-peran memuat email dan nama staf: tidak boleh disimpan cache mana pun.
fn ok<T: Serialize>(cid: CorrelationId, d: T) -> Response {
    let mut r = ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response();
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Use case terpasang; tidak = `503` (gagal tertutup).
fn accounts(state: &AppState) -> Result<&AdminAccounts, IdentityError> {
    state.admin_accounts().ok_or_else(|| {
        tracing::error!("admin_accounts_not_configured");
        IdentityError::Database
    })
}

fn body_error(e: &JsonRejection) -> IdentityError {
    match e {
        JsonRejection::MissingJsonContentType(_) => IdentityError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => IdentityError::Invalid(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => IdentityError::BadRequest,
    }
}

/// Daftar akun admin Ruang Sehat beserta status dan sub-perannya (US-208).
#[utoipa::path(
    get,
    path = "/backoffice/v1/admin-accounts",
    tag = "admin-accounts",
    operation_id = "admin_account_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Semua akun admin yang belum dihapus.", body = AdminAccountsEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 403, description = "Akun bukan Super Admin.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/problem+json")
    )
)]
async fn list_admin_accounts(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let svc = match accounts(&state) {
        Ok(s) => s,
        Err(e) => return fail(&state, cid, e),
    };
    let caller = principal.account_id();
    match svc.list_admins(caller).await {
        Ok(rows) => ok(
            cid,
            rows.into_iter()
                .map(|r| account_dto(r, caller))
                .collect::<Vec<_>>(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengganti sub-peran akun admin lain (US-208 AC1–AC3, AC6, AC7). Aturan: tidak untuk akun sendiri, tidak
/// mencabut Super Admin atau Auditor aktif terakhir, Auditor tidak digabung sub-peran lain, akun nonaktif
/// ditolak. Verifikator baru butuh `staff_nik`.
#[utoipa::path(
    put,
    path = "/backoffice/v1/admin-accounts/{account_id}/sub-roles",
    tag = "admin-accounts",
    operation_id = "admin_account_change_sub_roles",
    security(("bearer" = [])),
    params(("account_id" = String, Path, description = "ID akun admin (UUID).")),
    request_body(content = ChangeSubRolesRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Sub-peran diganti.", body = SubRolesChangedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 403, description = "Akun bukan Super Admin.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 404, description = "Akun admin tidak ada.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 409, description = "4090101: mengubah sub-peran akun sendiri. 4090103: Auditor aktif terakhir (4090102 tidak dapat terjadi di rute ini: pelaku selalu tetap Super Admin). 4090001: akun nonaktif.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 422, description = "Sub-peran kosong, tidak berubah, Auditor digabung sub-peran lain, atau NIK staf tidak valid atau kurang.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/problem+json")
    )
)]
async fn change_sub_roles(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<ChangeSubRolesRequest>, JsonRejection>,
) -> Response {
    // ID bukan UUID = tidak ada (404).
    let Ok(target) = Uuid::parse_str(&raw) else {
        return fail(&state, cid, IdentityError::NotFound);
    };
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let svc = match accounts(&state) {
        Ok(s) => s,
        Err(e) => return fail(&state, cid, e),
    };
    // IP klien wajib (TD-22, PRD §7.2 "Sumber"): tanpa IP event audit tidak dapat ditulis.
    let Some(ip) = principal.client_ip() else {
        tracing::error!(route = SUB_ROLES_ROUTE, "client_ip_missing");
        return fail(&state, cid, IdentityError::Audit);
    };
    let actor = AdminActor {
        account_id: principal.account_id(),
        context: AuditContext::new(
            principal.correlation_id(),
            Source::component(SourceComponent::Backoffice).ip(ip),
        ),
    };
    let wanted: BTreeSet<AdminSubRole> = req.sub_roles.iter().copied().map(Into::into).collect();
    let staff_nik = req.staff_nik.map(Sensitive::new);
    match svc
        .change_sub_roles_with_staff_nik(&actor, target, wanted, staff_nik)
        .await
    {
        Ok(diff) => ok(
            cid,
            SubRolesChangedDto {
                account_id: target.hyphenated().to_string(),
                granted: diff.granted.into_iter().map(SubRoleDto::from).collect(),
                revoked: diff.revoked.into_iter().map(SubRoleDto::from).collect(),
            },
        ),
        Err(e) => fail(&state, cid, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use authz::Policy;

    #[test]
    fn route_constant_matches_registered_path_and_every_route_is_super_admin_only() {
        let router = router();
        let entries: Vec<_> = router.registry().iter().collect();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().any(|((_, p), _)| p == SUB_ROLES_ROUTE));
        for ((_, path), policy) in entries {
            assert!(path.starts_with("/backoffice/v1/admin-accounts"), "{path}");
            assert_eq!(
                policy,
                &Policy::rs_admin(&[AdminSubRole::SuperAdmin]),
                "{path}"
            );
        }
    }

    #[test]
    fn sub_role_dto_codes_match_database_codes() {
        for r in AdminSubRole::ALL {
            let json = serde_json::to_string(&SubRoleDto::from(r)).unwrap_or_default();
            assert_eq!(json, format!("\"{}\"", r.as_str()));
            assert_eq!(AdminSubRole::from(SubRoleDto::from(r)), r);
        }
    }

    #[test]
    fn request_debug_does_not_leak_staff_nik() {
        let req = ChangeSubRolesRequest {
            sub_roles: vec![SubRoleDto::Verifier],
            staff_nik: Some("3201010101010001".into()),
        };
        assert!(!format!("{req:?}").contains("3201"));
    }
}
