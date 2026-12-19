//! Profil sesi admin Ruang Sehat `GET /backoffice/v1/me` (TD-89(a), KEPUTUSAN-620): email, sub-peran, dan aplikasi
//! Back Office pemanggil (CR-063), dipakai BFF backoffice untuk halaman pilih aplikasi dan menu sesuai sub-peran
//! (PRD §3.1 `[UP-18]`).
//!
//! Menu hanya kemudahan tampilan: otorisasi setiap endpoint tetap di kebijakan rutenya (ADR-012 butir 1), dan
//! endpoint ini tidak memberi hak apa pun. Kebijakan: admin Ruang Sehat dengan sub-peran apa pun
//! ([`AdminSubRole::ALL`]); token realm lain, tanpa token, sesi dicabut, atau akun nonaktif ditolak `401` oleh
//! middleware `authz`, admin tanpa sub-peran `403`. Sub-peran dibaca ulang dari PostgreSQL tanpa cache (M-13,
//! ADR-011 butir 8: database sumber kebenaran, bukan klaim token maupun cache Valkey), sehingga pencabutan
//! sub-peran langsung tercermin di isi respons setelah permintaan lolos middleware. Gerbang kebijakan itu sendiri
//! mengikuti cache resolver akun (TTL 30 detik bila penyegaran oleh penulis status gagal; TD-110 butir 3).
//! Respons `Cache-Control: no-store`.

use super::repo;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{AccountStatus, AdminApp, AdminSubRole, Policy, PolicyRouter, Principal};
use axum::Extension;
use axum::extract::State;
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{ApiError, FieldError, ResponseCode, Success, codes};
use foundation::CorrelationId;
use serde::Serialize;
use std::fmt;
use utoipa::ToSchema;
use utoipa_axum::routes;

/// Setiap admin Ruang Sehat yang memegang minimal satu sub-peran (KEPUTUSAN-620), tanpa syarat aplikasi Back Office:
/// profil ini yang menentukan aplikasi dan menu yang tampil (CR-063, `authz::AdminAppScope::Session` dipasang tabel
/// `backoffice_apps`).
fn any_admin() -> Policy {
    Policy::rs_admin(&AdminSubRole::ALL)
}

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(any_admin(), routes!(me))
}

/// Sub-peran admin Ruang Sehat (kode `rs_admin_role.sub_role`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum AdminProfileSubRole {
    SuperAdmin,
    Verifier,
    CustomerService,
    Finance,
    Content,
    Auditor,
    PrivacyOfficer,
}

impl From<AdminSubRole> for AdminProfileSubRole {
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

/// Aplikasi Back Office (kode `rs_admin_app_access.app`, CR-063).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum AdminProfileApp {
    PatientApp,
    PractitionerApp,
    CorporateWeb,
    PartnerPortal,
    PublicSite,
    General,
}

impl From<AdminApp> for AdminProfileApp {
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

/// Profil sesi admin pemanggil.
#[derive(Serialize, ToSchema)]
pub(super) struct AdminProfileDto {
    /// Email akun admin pemanggil (ditampilkan di bilah atas backoffice).
    #[schema(example = "admin@ruang-sehat.example")]
    email: String,
    /// Sub-peran aktif pemanggil saat ini, urut kode; dibaca ulang dari database setiap permintaan.
    sub_roles: Vec<AdminProfileSubRole>,
    /// Aplikasi Back Office yang boleh diakses pemanggil saat ini (CR-063), urut tampilan (Aplikasi Pasien lebih dulu,
    /// Umum terakhir); dibaca ulang dari database setiap permintaan. Kosong = belum diberi akses aplikasi apa pun.
    apps: Vec<AdminProfileApp>,
}

impl fmt::Debug for AdminProfileDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Email tidak dicetak ke log.
        f.debug_struct("AdminProfileDto")
            .field("sub_roles", &self.sub_roles)
            .field("apps", &self.apps)
            .finish_non_exhaustive()
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons profil sesi admin.
    AdminProfileEnvelope {
        data: AdminProfileDto
    }
);

/// Galat endpoint profil sesi admin (kode umum modul `00`, tanpa kode baru).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProfileError {
    /// Akun tidak ada lagi (terhapus) di bacaan segar (401).
    Gone,
    /// Akun nonaktif di bacaan segar (401).
    Inactive,
    /// PostgreSQL tidak tersedia (503; detail hanya di log).
    Database,
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Gone => "akun tidak ditemukan",
            Self::Inactive => "akun nonaktif",
            Self::Database => "database tidak tersedia",
        })
    }
}

impl std::error::Error for ProfileError {}

impl ApiError for ProfileError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::Gone => codes::UNAUTHENTICATED,
            Self::Inactive => codes::ACCOUNT_INACTIVE,
            Self::Database => codes::UNAVAILABLE,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        &[]
    }
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: ProfileError) -> Response {
    if e == ProfileError::Database {
        tracing::error!(error = "database", "admin_profile_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

/// Profil dari baris database: sub-peran dan aplikasi tidak dikenal diabaikan (tidak memberi hak, sama dengan resolver).
fn profile_from_row(row: repo::AdminProfileRow) -> Result<AdminProfileDto, ProfileError> {
    if AccountStatus::parse(&row.status) != Some(AccountStatus::Active) {
        return Err(ProfileError::Inactive);
    }
    let mut sub_roles: Vec<AdminSubRole> = row
        .sub_roles
        .iter()
        .filter_map(|r| AdminSubRole::parse(r))
        .collect();
    sub_roles.sort_by_key(|r| r.as_str());
    sub_roles.dedup();
    // Aplikasi tidak dikenal diabaikan; urutan tampilan AdminApp::ALL (CR-063).
    let apps = AdminApp::ALL
        .into_iter()
        .filter(|a| row.admin_apps.iter().any(|c| c == a.as_str()))
        .map(Into::into)
        .collect();
    Ok(AdminProfileDto {
        email: row.email,
        sub_roles: sub_roles.into_iter().map(Into::into).collect(),
        apps,
    })
}

/// Email, sub-peran, dan aplikasi Back Office admin pemanggil untuk halaman pilih aplikasi dan menu backoffice (TD-89(a),
/// CR-063). Bukan kontrol akses: setiap endpoint tetap menegakkan sub-peran dan aplikasinya sendiri.
#[utoipa::path(
    get,
    path = "/backoffice/v1/me",
    tag = "session",
    operation_id = "admin_profile_get",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Email, sub-peran, dan aplikasi Back Office aktif pemanggil saat ini.", body = AdminProfileEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau dari realm lain, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun bukan admin Ruang Sehat atau tidak memegang sub-peran apa pun.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn me(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let row = match repo::admin_profile(state.pool(), principal.account_id()).await {
        Ok(Some(row)) => row,
        Ok(None) => return fail(&state, cid, ProfileError::Gone),
        Err(_) => return fail(&state, cid, ProfileError::Database),
    };
    match profile_from_row(row) {
        Ok(dto) => no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(status: &str, roles: &[&str]) -> repo::AdminProfileRow {
        repo::AdminProfileRow {
            email: "admin@example.com".into(),
            status: status.into(),
            sub_roles: roles.iter().map(|r| (*r).to_string()).collect(),
            admin_apps: vec![],
        }
    }

    // trace: CR-063 (profil sesi memuat aplikasi Back Office pemanggil; kode tidak dikenal diabaikan)
    #[test]
    fn apps_follow_display_order_and_unknown_codes_are_ignored() {
        let mut r = row("active", &["verifier"]);
        r.admin_apps = vec![
            "general".into(),
            "semua_aplikasi".into(),
            "corporate_web".into(),
            "patient_app".into(),
        ];
        let p = profile_from_row(r).unwrap();
        assert_eq!(
            p.apps,
            [
                AdminProfileApp::PatientApp,
                AdminProfileApp::CorporateWeb,
                AdminProfileApp::General
            ]
        );
        assert!(
            profile_from_row(row("active", &["verifier"]))
                .unwrap()
                .apps
                .is_empty()
        );
        for a in AdminApp::ALL {
            let v = serde_json::to_value(AdminProfileApp::from(a)).unwrap();
            assert_eq!(v, serde_json::Value::String(a.as_str().to_string()));
        }
    }

    #[test]
    fn unknown_sub_roles_are_ignored_and_inactive_is_rejected() {
        let p = profile_from_row(row("active", &["verifier", "bukan_peran", "content"])).unwrap();
        assert_eq!(
            p.sub_roles,
            [AdminProfileSubRole::Content, AdminProfileSubRole::Verifier]
        );
        assert_eq!(
            profile_from_row(row("inactive", &["auditor"])).err(),
            Some(ProfileError::Inactive)
        );
        assert_eq!(
            profile_from_row(row("pending_activation", &["auditor"])).err(),
            Some(ProfileError::Inactive)
        );
        let p = profile_from_row(row("active", &[])).unwrap();
        assert!(p.sub_roles.is_empty());
    }

    #[test]
    fn errors_map_to_registered_codes() {
        assert_eq!(ProfileError::Gone.response_code().as_str(), "2001");
        assert_eq!(ProfileError::Inactive.response_code().as_str(), "2004");
        assert_eq!(ProfileError::Database.response_code().as_str(), "9003");
    }

    #[test]
    fn every_sub_role_is_serialized_with_its_database_code() {
        for r in AdminSubRole::ALL {
            let v = serde_json::to_value(AdminProfileSubRole::from(r)).unwrap();
            assert_eq!(v, serde_json::Value::String(r.as_str().to_string()));
        }
    }
}
