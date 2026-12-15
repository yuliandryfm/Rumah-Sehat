//! Handler atur ulang faktor kedua pasien (US-207 AC5): memulai oleh Layanan Pelanggan di backoffice
//! (`openapi/backoffice.json`) dan membuka tautan konfirmasi tanpa login di aplikasi pasien (`openapi/pasien.json`).
//! Proses `api` tidak memanggil Keycloak: efek Keycloak lewat niat worker IdP (ADR-030).

use super::admin_service::AdminActor;
use super::patient_factor_reset::{
    self as use_case, ConfirmDeps, FactorResetError, FactorResetState, FactorResetView,
    FactorResets,
};
use super::policy;
use super::rate::{Decision, DistributedLimiter, Scope};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess, ClientAddr};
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
use foundation::{CorrelationId, Sensitive, Uuid};
use observability::security;
use serde::{Deserialize, Serialize};
use std::fmt;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use utoipa_axum::routes;

const START_ROUTE: &str = "/backoffice/v1/patient-accounts/{account_id}/factor-resets";
const CONFIRM_ROUTE: &str = "/patient/v1/factor-reset-confirmations";

pub(super) fn backoffice_router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(
        policy::reset_patient_factor(),
        routes!(patient_factor_reset_start),
    )
}

pub(super) fn patient_router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(
        policy::factor_reset_confirmation(),
        routes!(patient_factor_reset_confirm),
    )
}

/// Keadaan atur ulang verifikasi WhatsApp terakhir akun pasien.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PatientFactorResetStateDto {
    /// Belum pernah dimulai.
    None,
    /// Tautan konfirmasi dikirim ke email akun dan belum dibuka; nomor lama tetap berlaku.
    AwaitingConfirmation,
    /// Tautan tidak dibuka dalam 60 menit; tidak ada yang berubah.
    Expired,
    /// Tautan dibuka; faktor sedang diatur ulang atau tautan pendaftaran nomor baru sedang dikirim.
    Processing,
    /// Nomor lama dan kode pemulihan dihapus, semua sesi diakhiri, tautan pendaftaran nomor baru terkirim ke email akun.
    Completed,
    /// Proses ditolak atau gagal; mulai ulang bila pasien masih membutuhkannya.
    Failed,
}

impl From<FactorResetState> for PatientFactorResetStateDto {
    fn from(s: FactorResetState) -> Self {
        match s {
            FactorResetState::None => Self::None,
            FactorResetState::AwaitingConfirmation => Self::AwaitingConfirmation,
            FactorResetState::Expired => Self::Expired,
            FactorResetState::Processing => Self::Processing,
            FactorResetState::Completed => Self::Completed,
            FactorResetState::Failed => Self::Failed,
        }
    }
}

/// Atur ulang verifikasi WhatsApp terakhir akun pasien.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientFactorResetDto {
    state: PatientFactorResetStateDto,
    /// Waktu pengajuan terakhir (RFC 3339); `null` bila belum pernah.
    #[schema(format = DateTime, nullable, example = "2026-12-14T03:00:00Z")]
    requested_at: Option<String>,
    /// Batas tautan konfirmasi berlaku (RFC 3339); hanya untuk `awaiting_confirmation`, selain itu `null`.
    #[schema(format = DateTime, nullable, example = "2026-12-14T04:00:00Z")]
    expires_at: Option<String>,
}

impl PatientFactorResetDto {
    pub(super) fn from_view(v: FactorResetView) -> Result<Self, FactorResetError> {
        let ts = |t: Option<time::OffsetDateTime>| {
            t.map(|t| t.format(&Rfc3339))
                .transpose()
                .map_err(|_| FactorResetError::Unavailable)
        };
        Ok(Self {
            state: v.state.into(),
            requested_at: ts(v.requested_at)?,
            expires_at: ts(v.expires_at)?,
        })
    }
}

/// Permintaan memulai atur ulang verifikasi WhatsApp.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PatientFactorResetRequest {
    /// Alasan, 1-500 karakter (misalnya ringkasan laporan pasien dan nomor tiket). Disimpan di pengajuan; audit hanya
    /// mencatat nama field-nya. Jangan menulis kode, password, atau nomor WhatsApp.
    #[schema(
        example = "Pasien melapor ponsel hilang dan kode pemulihan tidak tersimpan (tiket telepon 14 Des)",
        min_length = 1,
        max_length = 500
    )]
    reason: String,
}

impl fmt::Debug for PatientFactorResetRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PatientFactorResetRequest")
            .finish_non_exhaustive()
    }
}

/// Pengajuan atur ulang yang diterima.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientFactorResetStartedDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    account_id: String,
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    request_id: String,
    /// Selalu `awaiting_confirmation`.
    state: PatientFactorResetStateDto,
    /// Batas tautan konfirmasi berlaku (RFC 3339, 60 menit sejak pengajuan).
    #[schema(format = DateTime, example = "2026-12-14T04:00:00Z")]
    expires_at: String,
}

/// Pembukaan tautan konfirmasi atur ulang verifikasi.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PatientFactorResetConfirmationRequest {
    /// Token dari fragmen tautan email (`#t=<token>`), base64url 43 karakter.
    #[schema(
        example = "q3Yd0p9m2bH7xT1cV8sK4nR6wE5aZ0jL2uF9gP3oQ1i",
        min_length = 1,
        max_length = 64
    )]
    token: String,
}

impl fmt::Debug for PatientFactorResetConfirmationRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PatientFactorResetConfirmationRequest")
            .finish_non_exhaustive()
    }
}

/// Tautan diterima.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientFactorResetConfirmedDto {
    /// Selalu `processing`: verifikasi WhatsApp sedang diatur ulang; tunggu email berisi tautan pendaftaran nomor baru.
    state: PatientFactorResetStateDto,
}

envelope_schema!(
    /// Bentuk dokumentasi respons pengajuan atur ulang verifikasi diterima (202).
    PatientFactorResetStartedEnvelope {
        data: PatientFactorResetStartedDto,
        accepted
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons tautan atur ulang verifikasi diterima (202).
    PatientFactorResetConfirmedEnvelope {
        data: PatientFactorResetConfirmedDto,
        accepted
    }
);

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: FactorResetError) -> Response {
    if matches!(e, FactorResetError::Unavailable | FactorResetError::Audit) {
        tracing::error!(error = e.code(), "patient_factor_reset_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn body_error(e: &JsonRejection) -> FactorResetError {
    match e {
        e if crate::http_support::json_body_too_large(e) => FactorResetError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => FactorResetError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => FactorResetError::Invalid(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => FactorResetError::BadRequest,
    }
}

/// Memulai atur ulang verifikasi WhatsApp akun pasien (US-207 AC5). **Hanya Layanan Pelanggan**; Super Admin dan
/// sub-peran lain `403` (KU-03). Tautan konfirmasi sekali pakai berlaku 60 menit dikirim ke email akun (bukan ke kanal
/// tempat pasien menghubungi petugas). Belum ada yang berubah sampai pasien membuka tautan itu: nomor lama tetap
/// berlaku. Sesudah tautan dibuka, nomor dan kode pemulihan dihapus, semua sesi diakhiri, email pemberitahuan dikirim,
/// dan pasien mendaftarkan nomor baru lewat tautan kedua yang mewajibkan password akun. Petugas tidak pernah melihat
/// atau menetapkan password, nomor, kode WhatsApp, atau kode pemulihan. Pengajuan baru membatalkan tautan sebelumnya.
#[utoipa::path(
    post,
    path = "/backoffice/v1/patient-accounts/{account_id}/factor-resets",
    tag = "patient-accounts",
    operation_id = "patient_factor_reset_create",
    security(("bearer" = [])),
    params(("account_id" = String, Path, description = "ID akun pasien (UUID).")),
    request_body(content = PatientFactorResetRequest, content_type = "application/json"),
    responses(
        (status = 202, description = "Diterima: tautan konfirmasi dikirim ke email akun (`awaiting_confirmation`).", body = PatientFactorResetStartedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "2003: bukan Layanan Pelanggan (termasuk Super Admin).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun pasien tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: akun tidak aktif (pendaftaran belum selesai, nonaktif, atau dianonimkan) atau atur ulang sebelumnya masih diproses. 3149: email akun berganti kurang dari 72 jam lalu.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan kosong atau lebih dari 500 karakter.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "1006: sudah 3 pengajuan untuk akun ini dalam 24 jam.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn patient_factor_reset_start(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<PatientFactorResetRequest>, JsonRejection>,
) -> Response {
    let Ok(target) = Uuid::parse_str(&raw) else {
        return fail(&state, cid, FactorResetError::NotFound);
    };
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let Some(ip) = principal.client_ip() else {
        tracing::error!(route = START_ROUTE, "client_ip_missing");
        return fail(&state, cid, FactorResetError::Audit);
    };
    let actor = AdminActor {
        account_id: principal.account_id(),
        correlation_id: principal.correlation_id(),
        context: AuditContext::new(
            principal.correlation_id(),
            Source::component(SourceComponent::Backoffice).ip(ip),
        ),
    };
    let svc = FactorResets::new(state.pool(), state.clock());
    match svc.start(&actor, target, &req.reason).await {
        Ok(started) => match started.expires_at.format(&Rfc3339) {
            Ok(expires_at) => no_store(
                ApiSuccess(
                    Success::accepted(PatientFactorResetStartedDto {
                        account_id: target.hyphenated().to_string(),
                        request_id: started.request_id.hyphenated().to_string(),
                        state: PatientFactorResetStateDto::AwaitingConfirmation,
                        expires_at,
                    })
                    .with_correlation_id(cid),
                )
                .into_response(),
            ),
            Err(_) => fail(&state, cid, FactorResetError::Unavailable),
        },
        Err(e) => fail(&state, cid, e),
    }
}

async fn limited(limiter: &DistributedLimiter, addr: &ClientAddr) -> bool {
    match limiter.check(addr.0).await {
        Decision::Allowed => false,
        Decision::Limited { scope, first } => {
            if first && scope != Scope::Global {
                security::rate_limited(None, CONFIRM_ROUTE);
            }
            true
        }
    }
}

/// Membuka tautan konfirmasi atur ulang verifikasi WhatsApp (US-207 AC5), **tanpa login**: pasien yang kehilangan
/// nomor WhatsApp dan kode pemulihannya tidak dapat masuk. Token kedaluwarsa (60 menit sejak pengajuan), sudah
/// dipakai, digantikan pengajuan baru, milik akun yang tidak aktif atau yang email-nya berganti kurang dari 72 jam
/// lalu, atau berbentuk salah dijawab `409` `3148` yang sama dan tidak ada yang berubah. Diterima = verifikasi
/// WhatsApp diatur ulang di latar belakang (`processing`): semua sesi diakhiri, lalu email berisi tautan pendaftaran
/// nomor baru (password akun wajib dimasukkan lebih dulu) dan email pemberitahuan dikirim ke email akun.
#[utoipa::path(
    post,
    path = "/patient/v1/factor-reset-confirmations",
    tag = "registration",
    operation_id = "patient_factor_reset_confirmation_create",
    request_body(content = PatientFactorResetConfirmationRequest, content_type = "application/json"),
    responses(
        (status = 202, description = "Diterima: verifikasi WhatsApp sedang diatur ulang (`processing`); tunggu email tautan pendaftaran nomor baru.", body = PatientFactorResetConfirmedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "Tautan tidak berlaku (3148): kedaluwarsa, sudah dipakai, digantikan, akun tidak aktif, email akun baru berganti, atau berbentuk salah. Hubungi Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Badan tidak lengkap atau bertipe salah (1001).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Lebih dari batas per alamat IP (1006).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia; coba lagi.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn patient_factor_reset_confirm(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    addr: ClientAddr,
    body: Result<Json<PatientFactorResetConfirmationRequest>, JsonRejection>,
) -> Response {
    let guard = state.patient_registration();
    if limited(&guard.factor_reset_confirm_limiter, &addr).await {
        return fail(&state, cid, FactorResetError::RateLimited);
    }
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let token = Sensitive::new(req.token);
    let deps = ConfirmDeps {
        pool: state.pool(),
        clock: state.clock(),
        correlation_id: cid,
        client_ip: addr.0,
    };
    match use_case::confirm(&deps, &token).await {
        Ok(()) => no_store(
            ApiSuccess(
                Success::accepted(PatientFactorResetConfirmedDto {
                    state: PatientFactorResetStateDto::Processing,
                })
                .with_correlation_id(cid),
            )
            .into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use authz::{AdminSubRole, Policy, PublicReason};

    // trace: US-207 AC5 (hanya Layanan Pelanggan memulai; KU-03: Super Admin tidak ditambahkan, review keamanan
    // Checkpoint 2 B-01) dan pembukaan tautan tanpa login
    #[test]
    fn start_is_customer_service_only_and_confirmation_is_public() {
        let bo = backoffice_router();
        let entries: Vec<_> = bo.registry().iter().collect();
        assert_eq!(entries.len(), 1);
        let ((m, p), policy) = entries[0];
        assert_eq!((m.as_str(), p.as_str()), ("POST", START_ROUTE));
        assert_eq!(policy, &Policy::rs_admin(&[AdminSubRole::CustomerService]));
        let pat = patient_router();
        let entries: Vec<_> = pat.registry().iter().collect();
        assert_eq!(entries.len(), 1);
        let ((m, p), policy) = entries[0];
        assert_eq!((m.as_str(), p.as_str()), ("POST", CONFIRM_ROUTE));
        assert_eq!(policy, &Policy::Public(PublicReason::PatientFactorReset));
    }

    #[test]
    fn request_debug_does_not_leak_reason_or_token() {
        let r = PatientFactorResetRequest {
            reason: "Ponsel hilang".into(),
        };
        assert!(!format!("{r:?}").contains("Ponsel"));
        let c = PatientFactorResetConfirmationRequest {
            token: "sintetis".repeat(6),
        };
        assert!(!format!("{c:?}").contains("sintetis"));
    }
}
