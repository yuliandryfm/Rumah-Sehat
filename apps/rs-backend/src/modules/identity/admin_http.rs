//! Handler kelola akun admin Ruang Sehat (`/backoffice/v1/admin-accounts`, F1-T67; US-208 AC1–AC3, AC6, AC7).
//! Setiap rute berkebijakan Super Admin (`policy::manage_admins`); token, status akun, sesi, dan sub-peran
//! ditegakkan middleware `authz` sebelum handler, lalu use case membaca ulang hak Super Admin dari database di
//! dalam transaksi berkunci (M-13). Handler hanya mengurai DTO, memanggil satu fungsi use case, dan memetakan
//! hasil ke envelope ADR-034.
//!
//! Cakupan: daftar akun, ganti sub-peran, ganti aplikasi Back Office (CR-063), buat akun, nonaktifkan akun, dan batal
//! undangan (TD-653). Sejak US-208 TD-102 (ADR-030 langkah
//! 5) pembuatan dan penonaktifan hanya mencatat niat dan job worker IdP di transaksi beraudit; `api` tetap tidak
//! memegang klien `manage-users` (TD-26) dan `AdminAccounts` untuk `api` dipasang dengan `IdpNotConfigured`.
//! NIK staf (Verifikator, US-201 AC8) hanya diterima di badan permintaan, dibungkus
//! `Sensitive`, tidak masuk `Debug`, log, atau audit (E-11 hanya mencatat nama field).

use super::admin_service::{AdminAccounts, AdminActor, AdminListRow, NewAdminInput};
use super::error::IdentityError;
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use audit::{AuditContext, Source, SourceComponent};
use authz::{AccountStatus, AdminApp, AdminSubRole, PolicyRouter, Principal};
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
const APPS_ROUTE: &str = "/backoffice/v1/admin-accounts/{account_id}/apps";
const CREATE_ROUTE: &str = "/backoffice/v1/admin-accounts";
const DEACTIVATE_ROUTE: &str = "/backoffice/v1/admin-accounts/{account_id}/deactivate";
const CANCEL_INVITATION_ROUTE: &str =
    "/backoffice/v1/admin-accounts/{account_id}/cancel-invitation";

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(
            policy::manage_admins(),
            routes!(list_admin_accounts, create_admin_account),
        )
        .routes(policy::manage_admins(), routes!(change_sub_roles))
        .routes(policy::manage_admins(), routes!(change_apps))
        .routes(policy::manage_admins(), routes!(deactivate_admin_account))
        .routes(policy::manage_admins(), routes!(cancel_admin_invitation))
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

/// Aplikasi Back Office (CR-063; kode `rs_admin_app_access.app`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum AdminAppDto {
    /// Aplikasi Pasien.
    PatientApp,
    /// Aplikasi Tenaga Kesehatan.
    PractitionerApp,
    /// Web Korporat.
    CorporateWeb,
    /// Portal Rekanan.
    PartnerPortal,
    /// Situs Ruang Sehat.
    PublicSite,
    /// Umum (lintas aplikasi: keuangan platform, master, parameter, audit log, kelola admin).
    General,
}

impl From<AdminApp> for AdminAppDto {
    fn from(a: AdminApp) -> Self {
        match a {
            AdminApp::PatientApp => Self::PatientApp,
            AdminApp::PractitionerApp => Self::PractitionerApp,
            AdminApp::CorporateWeb => Self::CorporateWeb,
            AdminApp::PartnerPortal => Self::PartnerPortal,
            AdminApp::PublicSite => Self::PublicSite,
            AdminApp::General => Self::General,
        }
    }
}

impl From<AdminAppDto> for AdminApp {
    fn from(a: AdminAppDto) -> Self {
        match a {
            AdminAppDto::PatientApp => Self::PatientApp,
            AdminAppDto::PractitionerApp => Self::PractitionerApp,
            AdminAppDto::CorporateWeb => Self::CorporateWeb,
            AdminAppDto::PartnerPortal => Self::PartnerPortal,
            AdminAppDto::PublicSite => Self::PublicSite,
            AdminAppDto::General => Self::General,
        }
    }
}

/// Status akun admin.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum AdminStatusDto {
    /// Undangan diproses: worker IdP belum membuat pengguna Keycloak dan belum mengirim email undangan (ADR-030,
    /// US-208 TD-102). Biasanya hanya beberapa detik.
    PendingProvisioning,
    /// Menunggu aktivasi (undangan belum dipakai).
    PendingActivation,
    /// Aktif.
    Active,
    /// Nonaktif.
    Inactive,
    /// Undangan dibatalkan Super Admin (US-208 TD-653): akses tertutup, sub-peran dicabut; worker IdP sedang menghapus
    /// pengguna Keycloak undangan, sesudah itu akun hilang dari daftar.
    InvitationCancelled,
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
    /// Aplikasi Back Office yang boleh diakses (CR-063), urut tampilan (Aplikasi Pasien lebih dulu, Umum terakhir).
    apps: Vec<AdminAppDto>,
    /// Akun ini adalah pemanggil (sub-perannya tidak dapat diubah sendiri, AC3).
    is_self: bool,
}

fn account_dto(r: AdminListRow, caller: Uuid) -> AdminAccountDto {
    AdminAccountDto {
        account_id: r.id.hyphenated().to_string(),
        email: r.email,
        full_name: r.full_name,
        status: if r.invitation_cancelled {
            AdminStatusDto::InvitationCancelled
        } else if r.provisioning {
            AdminStatusDto::PendingProvisioning
        } else {
            r.status.into()
        },
        sub_roles: r.sub_roles.into_iter().map(SubRoleDto::from).collect(),
        apps: r.apps.into_iter().map(AdminAppDto::from).collect(),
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

/// Permintaan buat akun admin (US-208 AC1). Akun dibuat berstatus "undangan diproses"; worker IdP membuat pengguna
/// Keycloak dan mengirim undangan aktivasi sekali pakai 24 jam (verifikasi email, password, TOTP).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateAdminAccountRequest {
    /// Email kerja (username Keycloak), ASCII, 3-254 karakter; disimpan huruf kecil.
    #[schema(
        example = "staf.baru@ruangsehat.example",
        min_length = 3,
        max_length = 254
    )]
    email: String,
    /// Nama lengkap, 1-200 karakter.
    #[schema(example = "Staf Baru Sintetis", min_length = 1, max_length = 200)]
    full_name: String,
    /// Sub-peran (minimal satu). Auditor tidak boleh digabung dengan sub-peran lain (pemisahan tugas, AC6).
    #[schema(min_items = 1, max_items = 7)]
    sub_roles: Vec<SubRoleDto>,
    /// Aplikasi Back Office yang boleh diakses (CR-063, minimal satu). Akses endpoint = sub-peran **dan** aplikasi.
    #[schema(min_items = 1, max_items = 6)]
    apps: Vec<AdminAppDto>,
    /// NIK staf 16 digit; wajib hanya bila Verifikator dipilih (US-201 AC8). Hanya blind index yang disimpan;
    /// nilainya tidak pernah dicatat.
    #[schema(
        example = "3201010101010001",
        min_length = 16,
        max_length = 16,
        pattern = "^[0-9]{16}$"
    )]
    staff_nik: Option<String>,
}

impl fmt::Debug for CreateAdminAccountRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreateAdminAccountRequest")
            .finish_non_exhaustive()
    }
}

/// Akun admin yang baru dibuat.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AdminAccountCreatedDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    account_id: String,
    /// Selalu `pending_provisioning` saat dibuat; berpindah ke `pending_activation` setelah worker IdP
    /// mengirim undangan, lalu `active` setelah login pertama berhasil.
    status: AdminStatusDto,
}

/// Permintaan nonaktifkan akun admin (US-208 AC2, AC5, AC7).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct DeactivateAdminAccountRequest {
    /// Alasan penonaktifan, 1-500 karakter. Disimpan di akun; audit hanya mencatat nama field-nya.
    #[schema(example = "Kontrak kerja berakhir", min_length = 1, max_length = 500)]
    reason: String,
}

/// Akun admin yang dinonaktifkan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AdminAccountDeactivatedDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    account_id: String,
    /// Selalu `inactive`. Akses ke backend tertutup seketika; pengguna Keycloak dinonaktifkan dan sesinya diakhiri
    /// oleh worker IdP sesaat kemudian.
    status: AdminStatusDto,
}

/// Undangan admin yang dibatalkan (US-208 TD-653).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AdminInvitationCancelledDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    account_id: String,
    /// Selalu `invitation_cancelled`. Akses backend dan aktivasi akun tertutup seketika; tautan undangan Keycloak
    /// baru berhenti berlaku setelah worker IdP menghapus pengguna Keycloak undangan (TD-686).
    status: AdminStatusDto,
}

/// Permintaan ganti aplikasi Back Office (CR-063): daftar aplikasi yang diinginkan menggantikan yang dipegang sekarang.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ChangeAppsRequest {
    /// Seluruh aplikasi yang diinginkan (minimal satu).
    #[schema(min_items = 1, max_items = 6)]
    apps: Vec<AdminAppDto>,
}

/// Hasil ganti aplikasi Back Office.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AppsChangedDto {
    account_id: String,
    /// Aplikasi yang baru diberikan.
    granted: Vec<AdminAppDto>,
    /// Aplikasi yang dicabut.
    revoked: Vec<AdminAppDto>,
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

envelope_schema!(
    /// Bentuk dokumentasi respons daftar akun admin.
    AdminAccountsEnvelope {
        items: AdminAccountDto,
        AdminAccountsData
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons ganti sub-peran.
    SubRolesChangedEnvelope {
        data: SubRolesChangedDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons ganti aplikasi Back Office.
    AppsChangedEnvelope {
        data: AppsChangedDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons buat akun admin.
    AdminAccountCreatedEnvelope {
        data: AdminAccountCreatedDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons batal undangan admin.
    AdminInvitationCancelledEnvelope {
        data: AdminInvitationCancelledDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons nonaktifkan akun admin.
    AdminAccountDeactivatedEnvelope {
        data: AdminAccountDeactivatedDto
    }
);

fn created<T: Serialize>(cid: CorrelationId, d: T) -> Response {
    let mut r = ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response();
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Pelaku Super Admin beserta konteks audit backoffice; IP klien wajib (TD-22, PRD §7.2 "Sumber").
fn actor_of(principal: &Principal, route: &'static str) -> Result<AdminActor, IdentityError> {
    let Some(ip) = principal.client_ip() else {
        tracing::error!(route, "client_ip_missing");
        return Err(IdentityError::Audit);
    };
    Ok(AdminActor {
        account_id: principal.account_id(),
        correlation_id: principal.correlation_id(),
        context: AuditContext::new(
            principal.correlation_id(),
            Source::component(SourceComponent::Backoffice).ip(ip),
        ),
    })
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

/// Daftar tanpa paginasi.
fn list<T: Serialize>(cid: CorrelationId, d: Vec<T>) -> Response {
    let mut r = ApiSuccess(Success::list(d).with_correlation_id(cid)).into_response();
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

/// Daftar akun admin Ruang Sehat beserta status dan sub-perannya (US-208).
#[utoipa::path(
    get,
    path = "/backoffice/v1/admin-accounts",
    tag = "admin-accounts",
    operation_id = "admin_account_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Semua akun admin yang belum dihapus.", body = AdminAccountsEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun bukan Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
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
        Ok(rows) => list(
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
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun bukan Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun admin tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3101: mengubah sub-peran akun sendiri. 3103: Auditor aktif terakhir (3102 tidak dapat terjadi di rute ini: pelaku selalu tetap Super Admin). 3005: akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Sub-peran kosong, tidak berubah, Auditor digabung sub-peran lain, atau NIK staf tidak valid atau kurang.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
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
    let actor = match actor_of(&principal, SUB_ROLES_ROUTE) {
        Ok(a) => a,
        Err(e) => return fail(&state, cid, e),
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

/// Mengganti aplikasi Back Office akun admin lain (CR-063, KEPUTUSAN-1850). Aturan: tidak untuk akun sendiri, akun
/// nonaktif ditolak, minimal satu aplikasi, dan Super Admin atau Auditor aktif terakhir yang memegang aplikasi Umum tidak
/// kehilangan aplikasi Umum. Setiap aplikasi yang diberikan atau dicabut tercatat E-11; akses berlaku seketika.
#[utoipa::path(
    put,
    path = "/backoffice/v1/admin-accounts/{account_id}/apps",
    tag = "admin-accounts",
    operation_id = "admin_account_change_apps",
    security(("bearer" = [])),
    params(("account_id" = String, Path, description = "ID akun admin (UUID).")),
    request_body(content = ChangeAppsRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Aplikasi diganti.", body = AppsChangedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun bukan Super Admin atau tidak memegang aplikasi Umum.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun admin tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3101: mengubah aplikasi akun sendiri. 3103: Auditor aktif terakhir yang memegang aplikasi Umum (3102 tidak dapat terjadi di rute ini: pelaku selalu tetap Super Admin dengan aplikasi Umum). 3005: akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Aplikasi kosong atau tidak berubah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn change_apps(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<ChangeAppsRequest>, JsonRejection>,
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
    let actor = match actor_of(&principal, APPS_ROUTE) {
        Ok(a) => a,
        Err(e) => return fail(&state, cid, e),
    };
    let wanted: BTreeSet<AdminApp> = req.apps.iter().copied().map(Into::into).collect();
    match svc.change_apps(&actor, target, wanted).await {
        Ok(diff) => ok(
            cid,
            AppsChangedDto {
                account_id: target.hyphenated().to_string(),
                granted: diff.granted.into_iter().map(AdminAppDto::from).collect(),
                revoked: diff.revoked.into_iter().map(AdminAppDto::from).collect(),
            },
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// Membuat akun admin Ruang Sehat (US-208 AC1, TD-102). Akun berstatus "undangan diproses"; worker IdP membuat
/// pengguna Keycloak tanpa kredensial lalu mengirim undangan aktivasi sekali pakai 24 jam (verifikasi email,
/// password, TOTP; MFA wajib saat pertama masuk). Proses `api` tidak memanggil Keycloak (ADR-030).
#[utoipa::path(
    post,
    path = "/backoffice/v1/admin-accounts",
    tag = "admin-accounts",
    operation_id = "admin_account_create",
    security(("bearer" = [])),
    request_body(content = CreateAdminAccountRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Akun dibuat; undangan diproses worker IdP.", body = AdminAccountCreatedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun bukan Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Email atau nama tidak valid, email sudah terdaftar di realm admin (`email`/`already_registered`), sub-peran kosong, aplikasi kosong, Auditor digabung sub-peran lain, atau NIK staf Verifikator tidak valid atau kurang.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn create_admin_account(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<CreateAdminAccountRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let svc = match accounts(&state) {
        Ok(s) => s,
        Err(e) => return fail(&state, cid, e),
    };
    let actor = match actor_of(&principal, CREATE_ROUTE) {
        Ok(a) => a,
        Err(e) => return fail(&state, cid, e),
    };
    let input = NewAdminInput {
        email: req.email,
        full_name: req.full_name,
        sub_roles: req.sub_roles.iter().copied().map(Into::into).collect(),
        apps: req.apps.iter().copied().map(Into::into).collect(),
        staff_nik: req.staff_nik.map(Sensitive::new),
    };
    match svc.create_admin(&actor, input).await {
        Ok(v) => created(
            cid,
            AdminAccountCreatedDto {
                account_id: v.account_id.hyphenated().to_string(),
                status: AdminStatusDto::PendingProvisioning,
            },
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// Menonaktifkan akun admin lain (US-208 AC2, AC5, AC7, TD-102). Aturan: bukan akun sendiri, bukan Super Admin
/// atau Auditor aktif terakhir, akun belum nonaktif, dan undangannya sudah selesai diproses. Akses ke backend
/// tertutup seketika; worker IdP menonaktifkan pengguna Keycloak dan mengakhiri sesinya.
#[utoipa::path(
    post,
    path = "/backoffice/v1/admin-accounts/{account_id}/deactivate",
    tag = "admin-accounts",
    operation_id = "admin_account_deactivate",
    security(("bearer" = [])),
    params(("account_id" = String, Path, description = "ID akun admin (UUID).")),
    request_body(content = DeactivateAdminAccountRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Akun dinonaktifkan.", body = AdminAccountDeactivatedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun bukan Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun admin tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3101: menonaktifkan akun sendiri. 3102: Super Admin aktif terakhir. 3103: Auditor aktif terakhir. 3005: akun sudah nonaktif atau undangannya masih diproses (coba sesaat lagi).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan kosong atau lebih dari 500 karakter.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn deactivate_admin_account(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<DeactivateAdminAccountRequest>, JsonRejection>,
) -> Response {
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
    let actor = match actor_of(&principal, DEACTIVATE_ROUTE) {
        Ok(a) => a,
        Err(e) => return fail(&state, cid, e),
    };
    match svc.deactivate_admin(&actor, target, &req.reason).await {
        Ok(_) => ok(
            cid,
            AdminAccountDeactivatedDto {
                account_id: target.hyphenated().to_string(),
                status: AdminStatusDto::Inactive,
            },
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// Membatalkan undangan admin yang belum diterima (US-208 TD-653, `[USER]` 2026-12-12 "A"). Tanpa badan permintaan dan
/// tanpa alasan. Semua sub-peran undangan dicabut dan NIK staf dikosongkan; undangan yang masih diproses dihapus
/// seketika, undangan yang sudah terkirim ditutup seketika lalu pengguna Keycloak-nya dihapus worker IdP (proses `api`
/// tidak memanggil Keycloak, ADR-030). Aksi dan penolakannya tercatat E-10.
#[utoipa::path(
    post,
    path = "/backoffice/v1/admin-accounts/{account_id}/cancel-invitation",
    tag = "admin-accounts",
    operation_id = "admin_account_cancel_invitation",
    security(("bearer" = [])),
    params(("account_id" = String, Path, description = "ID akun admin (UUID).")),
    responses(
        (status = 200, description = "Undangan dibatalkan.", body = AdminInvitationCancelledEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "2003: akun bukan Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun admin tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: undangan sudah diterima (akun aktif), sudah dibatalkan, atau akun sudah dinonaktifkan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn cancel_admin_invitation(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let Ok(target) = Uuid::parse_str(&raw) else {
        return fail(&state, cid, IdentityError::NotFound);
    };
    let svc = match accounts(&state) {
        Ok(s) => s,
        Err(e) => return fail(&state, cid, e),
    };
    let actor = match actor_of(&principal, CANCEL_INVITATION_ROUTE) {
        Ok(a) => a,
        Err(e) => return fail(&state, cid, e),
    };
    match svc.cancel_invitation(&actor, target).await {
        Ok(_) => ok(
            cid,
            AdminInvitationCancelledDto {
                account_id: target.hyphenated().to_string(),
                status: AdminStatusDto::InvitationCancelled,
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
        assert_eq!(entries.len(), 6);
        assert!(entries.iter().any(|((_, p), _)| p == SUB_ROLES_ROUTE));
        assert!(
            entries
                .iter()
                .any(|((m, p), _)| m == "PUT" && p == APPS_ROUTE)
        );
        assert!(
            entries
                .iter()
                .any(|((m, p), _)| m == "POST" && p == CREATE_ROUTE)
        );
        assert!(
            entries
                .iter()
                .any(|((m, p), _)| m == "POST" && p == DEACTIVATE_ROUTE)
        );
        assert!(
            entries
                .iter()
                .any(|((m, p), _)| m == "POST" && p == CANCEL_INVITATION_ROUTE)
        );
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

    // trace: CR-063 (kode aplikasi di API = kode `rs_admin_app_access.app`)
    #[test]
    fn app_dto_codes_match_database_codes() {
        for a in AdminApp::ALL {
            let json = serde_json::to_string(&AdminAppDto::from(a)).unwrap_or_default();
            assert_eq!(json, format!("\"{}\"", a.as_str()));
            assert_eq!(AdminApp::from(AdminAppDto::from(a)), a);
        }
    }

    #[test]
    fn request_debug_does_not_leak_staff_nik() {
        let req = ChangeSubRolesRequest {
            sub_roles: vec![SubRoleDto::Verifier],
            staff_nik: Some("3201010101010001".into()),
        };
        assert!(!format!("{req:?}").contains("3201"));
        let create = CreateAdminAccountRequest {
            email: "staf.baru@ruangsehat.example".into(),
            full_name: "Staf Baru".into(),
            sub_roles: vec![SubRoleDto::Verifier],
            apps: vec![AdminAppDto::PatientApp],
            staff_nik: Some("3201010101010001".into()),
        };
        let dump = format!("{create:?}");
        assert!(!dump.contains("3201") && !dump.contains("staf.baru") && !dump.contains("Staf"));
    }
}
