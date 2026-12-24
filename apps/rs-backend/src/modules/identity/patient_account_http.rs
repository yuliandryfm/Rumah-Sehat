//! Handler kelola akun pasien backoffice (US-207 AC1, AC4; `openapi/backoffice.json`): cari akun pasien dengan email
//! persis, nonaktifkan, dan aktifkan kembali. Kebijakan rute Super Admin + Layanan Pelanggan
//! (`policy::manage_patient_accounts`); use case membaca ulang sub-peran pelaku dari database (M-13). Proses `api`
//! tidak memanggil Keycloak: efek Keycloak lewat niat worker IdP (ADR-030).

use super::admin_service::AdminActor;
use super::patient_account::{DeactivationState, PatientAccountError, PatientAccounts};
use super::patient_account_repo::PatientAccountRow;
use super::patient_factor_reset::FactorResets;
use super::patient_factor_reset_http::PatientFactorResetDto;
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use audit::{AuditContext, Source, SourceComponent};
use authz::{PolicyRouter, Principal};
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
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use utoipa_axum::routes;

/// Pola rute untuk log (pencarian tidak menulis audit; dipakai test registrasi rute).
#[cfg(test)]
const SEARCH_ROUTE: &str = "/backoffice/v1/patient-account-searches";
const DEACTIVATE_ROUTE: &str = "/backoffice/v1/patient-accounts/{account_id}/deactivate";
const REACTIVATE_ROUTE: &str = "/backoffice/v1/patient-accounts/{account_id}/reactivate";

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(
            policy::manage_patient_accounts(),
            routes!(search_patient_accounts),
        )
        .routes(
            policy::manage_patient_accounts(),
            routes!(deactivate_patient_account),
        )
        .routes(
            policy::manage_patient_accounts(),
            routes!(reactivate_patient_account),
        )
}

/// Status akun pasien.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PatientAccountStatusDto {
    /// Pendaftaran belum selesai (email belum diverifikasi atau aktivasi belum selesai): tidak dapat dinonaktifkan.
    PendingActivation,
    /// Aktif.
    Active,
    /// Nonaktif: tidak dapat masuk dan sesi terbuka ditolak (KU-10).
    Inactive,
}

fn status_dto(raw: &str) -> PatientAccountStatusDto {
    match raw {
        "active" => PatientAccountStatusDto::Active,
        "inactive" => PatientAccountStatusDto::Inactive,
        _ => PatientAccountStatusDto::PendingActivation,
    }
}

/// Keadaan penonaktifan akun nonaktif (dari proses penonaktifan terakhir di server autentikasi).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PatientDeactivationStateDto {
    /// Masih diproses: login sedang ditutup dan sesi diakhiri (coba aktifkan kembali sesaat lagi).
    Processing,
    /// Tuntas: login ditutup dan setiap sesi diakhiri; akun dapat diaktifkan kembali.
    Completed,
    /// Tidak tuntas (gagal atau ditolak): sesi lama belum pasti diakhiri. Akun tidak dapat diaktifkan kembali sebelum
    /// dinonaktifkan lagi.
    Incomplete,
}

/// Satu akun pasien.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientAccountDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    account_id: String,
    #[schema(example = "pasien.sintetis@contoh.invalid")]
    email: String,
    /// Nama di akun; kosong bila pasien belum mengisinya.
    #[schema(example = "Pasien Sintetis")]
    full_name: Option<String>,
    status: PatientAccountStatusDto,
    /// Alasan perubahan status terakhir oleh admin (penonaktifan atau pengaktifan kembali); kosong bila belum pernah.
    #[schema(example = "Laporan penyalahgunaan akun dari pasien")]
    status_reason: Option<String>,
    /// Waktu status terakhir berubah (RFC 3339).
    #[schema(example = "2026-12-14T03:00:00Z")]
    status_changed_at: String,
    /// Waktu akun dibuat (RFC 3339).
    #[schema(example = "2026-11-20T08:15:00Z")]
    registered_at: String,
    /// Data pribadi akun sudah dianonimkan (tidak dapat diaktifkan kembali).
    anonymized: bool,
    /// Keadaan penonaktifan; hanya untuk akun `inactive`, selain itu `null`.
    deactivation_state: Option<PatientDeactivationStateDto>,
    /// Atur ulang verifikasi WhatsApp terakhir (US-207 AC5).
    factor_reset: PatientFactorResetDto,
}

fn account_dto(
    r: PatientAccountRow,
    factor_reset: PatientFactorResetDto,
) -> Result<PatientAccountDto, PatientAccountError> {
    let ts = |t: time::OffsetDateTime| {
        t.format(&Rfc3339)
            .map_err(|_| PatientAccountError::Unavailable)
    };
    let deactivation_state = (r.status == "inactive").then(|| {
        match DeactivationState::from_last(r.last_deactivation.as_deref()) {
            DeactivationState::Processing => PatientDeactivationStateDto::Processing,
            DeactivationState::Completed => PatientDeactivationStateDto::Completed,
            DeactivationState::Incomplete => PatientDeactivationStateDto::Incomplete,
        }
    });
    Ok(PatientAccountDto {
        account_id: r.id.hyphenated().to_string(),
        deactivation_state,
        status: status_dto(&r.status),
        status_changed_at: ts(r.status_changed_at)?,
        registered_at: ts(r.created_at)?,
        email: r.email,
        full_name: r.full_name,
        status_reason: r.status_reason,
        anonymized: r.anonymized,
        factor_reset,
    })
}

/// Permintaan cari akun pasien.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PatientAccountSearchRequest {
    /// Email akun pasien, dicocokkan persis (tanpa pencarian sebagian; huruf besar/kecil diabaikan).
    #[schema(
        example = "pasien.sintetis@contoh.invalid",
        min_length = 3,
        max_length = 254
    )]
    email: String,
}

impl fmt::Debug for PatientAccountSearchRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PatientAccountSearchRequest")
            .finish_non_exhaustive()
    }
}

/// Permintaan nonaktifkan atau aktifkan kembali akun pasien.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PatientAccountStatusRequest {
    /// Alasan, 1-500 karakter. Disimpan di akun; audit hanya mencatat nama field-nya.
    #[schema(
        example = "Laporan penyalahgunaan akun dari pasien",
        min_length = 1,
        max_length = 500
    )]
    reason: String,
}

impl fmt::Debug for PatientAccountStatusRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PatientAccountStatusRequest")
            .finish_non_exhaustive()
    }
}

/// Hasil perubahan status akun pasien.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientAccountStatusChangedDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    account_id: String,
    /// Status baru (`inactive` sesudah nonaktifkan, `active` sesudah aktifkan kembali).
    status: PatientAccountStatusDto,
}

envelope_schema!(
    /// Bentuk dokumentasi respons cari akun pasien.
    PatientAccountsEnvelope {
        items: PatientAccountDto,
        PatientAccountsData
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons perubahan status akun pasien.
    PatientAccountStatusChangedEnvelope {
        data: PatientAccountStatusChangedDto
    }
);

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: PatientAccountError) -> Response {
    if matches!(
        e,
        PatientAccountError::Unavailable | PatientAccountError::Audit
    ) {
        tracing::error!(error = e.code(), "patient_accounts_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn body_error(e: &JsonRejection) -> PatientAccountError {
    match e {
        e if crate::http_support::json_body_too_large(e) => PatientAccountError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => PatientAccountError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => PatientAccountError::Invalid(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => PatientAccountError::BadRequest,
    }
}

/// Use case terpasang; penyegar cache akun wajib (tanpa itu = `503`, gagal-tertutup).
fn accounts(state: &AppState) -> Result<PatientAccounts<'_>, PatientAccountError> {
    let Some(directory) = state.session_revocations() else {
        tracing::error!("patient_accounts_directory_not_configured");
        return Err(PatientAccountError::Unavailable);
    };
    Ok(PatientAccounts::new(
        state.pool(),
        state.shared_clock(),
        directory,
    ))
}

/// Pelaku beserta konteks audit backoffice; IP klien wajib (TD-22, PRD §7.2 "Sumber").
fn actor_of(principal: &Principal, route: &'static str) -> Result<AdminActor, PatientAccountError> {
    let Some(ip) = principal.client_ip() else {
        tracing::error!(route, "client_ip_missing");
        return Err(PatientAccountError::Audit);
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

/// Mencari akun pasien dengan email persis (US-207, layar Akun pasien). Hanya Super Admin dan Layanan Pelanggan.
#[utoipa::path(
    post,
    path = "/backoffice/v1/patient-account-searches",
    tag = "patient-accounts",
    operation_id = "patient_account_search",
    security(("bearer" = [])),
    request_body(content = PatientAccountSearchRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Akun pasien dengan email itu (kosong bila tidak ada).", body = PatientAccountsEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "2003: bukan Super Admin atau Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Email tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn search_patient_accounts(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<PatientAccountSearchRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let svc = match accounts(&state) {
        Ok(s) => s,
        Err(e) => return fail(&state, cid, e),
    };
    let rows = match svc.search(principal.account_id(), &req.email).await {
        Ok(r) => r,
        Err(e) => return fail(&state, cid, e),
    };
    let resets = FactorResets::new(state.pool(), state.clock());
    let mut items = Vec::with_capacity(rows.len());
    for r in rows {
        let reset = match resets
            .latest(r.id)
            .await
            .and_then(PatientFactorResetDto::from_view)
        {
            Ok(v) => v,
            Err(_) => return fail(&state, cid, PatientAccountError::Unavailable),
        };
        match account_dto(r, reset) {
            Ok(v) => items.push(v),
            Err(e) => return fail(&state, cid, e),
        }
    }
    no_store(ApiSuccess(Success::list(items).with_correlation_id(cid)).into_response())
}

async fn change_status(
    state: AppState,
    cid: CorrelationId,
    principal: Principal,
    raw: String,
    body: Result<Json<PatientAccountStatusRequest>, JsonRejection>,
    deactivate: bool,
) -> Response {
    let Ok(target) = Uuid::parse_str(&raw) else {
        return fail(&state, cid, PatientAccountError::NotFound);
    };
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let svc = match accounts(&state) {
        Ok(s) => s,
        Err(e) => return fail(&state, cid, e),
    };
    let route = if deactivate {
        DEACTIVATE_ROUTE
    } else {
        REACTIVATE_ROUTE
    };
    let actor = match actor_of(&principal, route) {
        Ok(a) => a,
        Err(e) => return fail(&state, cid, e),
    };
    let (result, status) = if deactivate {
        (
            svc.deactivate(&actor, target, &req.reason).await,
            PatientAccountStatusDto::Inactive,
        )
    } else {
        (
            svc.reactivate(&actor, target, &req.reason).await,
            PatientAccountStatusDto::Active,
        )
    };
    match result {
        Ok(_) => no_store(
            ApiSuccess(
                Success::ok(PatientAccountStatusChangedDto {
                    account_id: target.hyphenated().to_string(),
                    status,
                })
                .with_correlation_id(cid),
            )
            .into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// Menonaktifkan akun pasien dengan alasan (US-207 AC1). Akses ke API tertutup seketika (KU-10); worker IdP
/// menonaktifkan login, mencabut sesi, dan mengakhirinya di server autentikasi sesaat kemudian. Akun yang sudah nonaktif
/// tetapi penonaktifannya tidak tuntas (`deactivation_state` = `incomplete`) dapat dinonaktifkan lagi.
#[utoipa::path(
    post,
    path = "/backoffice/v1/patient-accounts/{account_id}/deactivate",
    tag = "patient-accounts",
    operation_id = "patient_account_deactivate",
    security(("bearer" = [])),
    params(("account_id" = String, Path, description = "ID akun pasien (UUID).")),
    request_body(content = PatientAccountStatusRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Akun dinonaktifkan.", body = PatientAccountStatusChangedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "2003: bukan Super Admin atau Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun pasien tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: akun tidak dapat dinonaktifkan (pendaftaran belum selesai, sudah nonaktif dengan penonaktifan tuntas, penonaktifan sebelumnya masih diproses, atau pasien masih punya pesanan terbayar yang belum selesai, US-207 AC3).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan kosong atau lebih dari 500 karakter.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn deactivate_patient_account(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<PatientAccountStatusRequest>, JsonRejection>,
) -> Response {
    change_status(state, cid, principal, raw, body, true).await
}

/// Mengaktifkan kembali akun pasien nonaktif dengan alasan (US-207 AC4). Akses ke API pulih seketika; login pulih
/// setelah worker IdP mengaktifkan kembali pengguna di server autentikasi.
#[utoipa::path(
    post,
    path = "/backoffice/v1/patient-accounts/{account_id}/reactivate",
    tag = "patient-accounts",
    operation_id = "patient_account_reactivate",
    security(("bearer" = [])),
    params(("account_id" = String, Path, description = "ID akun pasien (UUID).")),
    request_body(content = PatientAccountStatusRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Akun diaktifkan kembali.", body = PatientAccountStatusChangedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "2003: bukan Super Admin atau Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun pasien tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: akun tidak nonaktif, datanya sudah dianonimkan, penonaktifan sebelumnya masih diproses (coba sesaat lagi), atau penonaktifan sebelumnya tidak tuntas (nonaktifkan lagi dulu).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan kosong atau lebih dari 500 karakter.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn reactivate_patient_account(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<PatientAccountStatusRequest>, JsonRejection>,
) -> Response {
    change_status(state, cid, principal, raw, body, false).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use authz::{AdminSubRole, Policy};

    #[test]
    fn routes_are_registered_for_super_admin_and_customer_service_only() {
        let router = router();
        let entries: Vec<_> = router.registry().iter().collect();
        assert_eq!(entries.len(), 3);
        for (m, p) in [
            ("POST", SEARCH_ROUTE),
            ("POST", DEACTIVATE_ROUTE),
            ("POST", REACTIVATE_ROUTE),
        ] {
            assert!(
                entries.iter().any(|((em, ep), _)| em == m && ep == p),
                "{m} {p}"
            );
        }
        for (_, policy) in entries {
            assert_eq!(
                policy,
                &Policy::rs_admin(&[AdminSubRole::SuperAdmin, AdminSubRole::CustomerService])
            );
        }
    }

    #[test]
    fn request_debug_does_not_leak_email_or_reason() {
        let s = PatientAccountSearchRequest {
            email: "pasien.sintetis@contoh.invalid".into(),
        };
        assert!(!format!("{s:?}").contains("pasien"));
        let r = PatientAccountStatusRequest {
            reason: "Laporan penyalahgunaan".into(),
        };
        assert!(!format!("{r:?}").contains("Laporan"));
    }
}
