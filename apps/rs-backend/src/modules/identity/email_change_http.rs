//! Handler ubah email pasien (`/patient/v1`, F1-T57; US-105 AC4, AC4a–AC4e). Semua rute berkebijakan akun pasien
//! (token, status akun, dan sesi ditegakkan middleware `authz`); handler mengurai DTO, memanggil satu use case
//! [`super::email_change`], dan memetakan hasil ke envelope ADR-034.

use super::email_change::{
    self as use_case, EmailChangeDeps, EmailChangeState, EmailChangeStatusView,
};
use super::error::EmailChangeError;
use super::policy;
use super::rate::{Decision, DistributedLimiter, Scope};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess, ClientAddr};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, State};
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Sensitive};
use observability::security;
use serde::{Deserialize, Serialize};
use std::fmt;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use utoipa_axum::routes;

const REQUESTS_ROUTE: &str = "/patient/v1/email-change-requests";
const CONFIRMATIONS_ROUTE: &str = "/patient/v1/email-change-confirmations";

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::patient(), routes!(email_change_submit))
        .routes(policy::patient(), routes!(email_change_confirm))
        .routes(policy::patient(), routes!(email_change_status))
}

/// Pengajuan email baru (US-105 AC4).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct EmailChangeRequest {
    /// Email baru. Huruf besar/kecil tidak dibedakan; tidak boleh sama dengan email sekarang.
    #[schema(
        example = "pasien.baru@example.com",
        max_length = 254,
        pattern = r"^[A-Za-z0-9_+-]+(\.[A-Za-z0-9_+-]+)*@[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?(\.[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?)+$"
    )]
    new_email: String,
}

impl fmt::Debug for EmailChangeRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EmailChangeRequest").finish_non_exhaustive()
    }
}

/// Penukaran token tautan ubah email (US-105 AC4c, AC4d).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct EmailChangeConfirmationRequest {
    /// Token dari fragmen tautan email (`#t=<token>`), base64url 43 karakter.
    #[schema(
        example = "q3Yd0p9m2bH7xT1cV8sK4nR6wE5aZ0jL2uF9gP3oQ1i",
        min_length = 1,
        max_length = 64
    )]
    token: String,
}

impl fmt::Debug for EmailChangeConfirmationRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EmailChangeConfirmationRequest")
            .finish_non_exhaustive()
    }
}

/// Keadaan pengajuan ubah email.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum EmailChangeStateDto {
    /// Belum pernah mengajukan.
    None,
    /// Menunggu tautan di email baru dibuka (24 jam).
    AwaitingConfirmation,
    /// Tautan lewat 24 jam tanpa dibuka; ajukan ulang.
    Expired,
    /// Tautan sudah dibuka; email sedang diganti.
    Processing,
    /// Email sudah berganti.
    Completed,
    /// Email tidak berganti (mis. alamat keburu dipakai akun lain); ajukan ulang.
    Failed,
}

impl From<EmailChangeState> for EmailChangeStateDto {
    fn from(s: EmailChangeState) -> Self {
        match s {
            EmailChangeState::None => Self::None,
            EmailChangeState::AwaitingConfirmation => Self::AwaitingConfirmation,
            EmailChangeState::Expired => Self::Expired,
            EmailChangeState::Processing => Self::Processing,
            EmailChangeState::Completed => Self::Completed,
            EmailChangeState::Failed => Self::Failed,
        }
    }
}

/// Keadaan pengajuan ubah email terakhir.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct EmailChangeStatusDto {
    /// Keadaan.
    state: EmailChangeStateDto,
    /// Batas tautan berlaku (RFC 3339); hanya untuk `awaiting_confirmation`, selain itu `null`.
    #[schema(format = DateTime, nullable)]
    expires_at: Option<String>,
}

impl EmailChangeStatusDto {
    fn from_view(v: EmailChangeStatusView) -> Result<Self, EmailChangeError> {
        let expires_at = v
            .expires_at
            .map(|t| t.format(&Rfc3339))
            .transpose()
            .map_err(|_| EmailChangeError::Unavailable)?;
        Ok(Self {
            state: v.state.into(),
            expires_at,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons pengajuan dan penukaran ubah email diterima (202).
    EmailChangeAcceptedEnvelope {
        data: EmailChangeStatusDto,
        accepted
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons keadaan ubah email (200).
    EmailChangeStatusEnvelope {
        data: EmailChangeStatusDto
    }
);

fn fail(state: &AppState, cid: CorrelationId, e: EmailChangeError) -> Response {
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

/// Galat pembacaan badan JSON; teks galat serde tidak diteruskan.
fn body_error(e: &JsonRejection) -> EmailChangeError {
    match e {
        e if crate::http_support::json_body_too_large(e) => EmailChangeError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => EmailChangeError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => EmailChangeError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => EmailChangeError::BadRequest,
    }
}

async fn limited(limiter: &DistributedLimiter, addr: &ClientAddr, route: &'static str) -> bool {
    match limiter.check(addr.0).await {
        Decision::Allowed => false,
        Decision::Limited { scope, first } => {
            if first && scope != Scope::Global {
                security::rate_limited(None, route);
            }
            true
        }
    }
}

fn deps<'a>(state: &'a AppState, cid: CorrelationId, addr: &ClientAddr) -> EmailChangeDeps<'a> {
    EmailChangeDeps {
        pool: state.pool(),
        clock: state.clock(),
        correlation_id: cid,
        client_ip: addr.0,
        quota: state.patient_registration().quota.as_ref(),
    }
}

fn accepted(cid: CorrelationId, state: EmailChangeState) -> Response {
    ApiSuccess(
        Success::accepted(EmailChangeStatusDto {
            state: state.into(),
            expires_at: None,
        })
        .with_correlation_id(cid),
    )
    .into_response()
}

/// Mengajukan email baru (US-105 AC4, AC4a, AC4b, AC4e). Menuntut autentikasi dalam 5 menit terakhir: bila tidak,
/// `401` `2008` dan aplikasi memicu masuk ulang `max_age=0` (kode WhatsApp diminta lagi) lalu mengirim ulang.
/// Tautan sekali pakai berlaku 24 jam dikirim ke email baru; email lama tetap dipakai sampai tautan dibuka, dan
/// pengajuan baru membatalkan tautan sebelumnya. Bila email baru sudah dipakai akun lain, respons sama persis (`202`
/// `awaiting_confirmation`), pemegang alamat menerima pemberitahuan, dan email akun tidak berubah. Respons ditahan
/// sampai 900 ms sejak permintaan diterima (UP-73).
#[utoipa::path(
    post,
    path = "/patient/v1/email-change-requests",
    tag = "profile",
    operation_id = "email_change_request_create",
    security(("bearer" = [])),
    request_body(content = EmailChangeRequest, content_type = "application/json"),
    responses(
        (status = 202, description = "Diterima: periksa email baru (sama untuk alamat bebas dan alamat yang sudah dipakai).", body = EmailChangeAcceptedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun nonaktif, atau autentikasi terakhir lebih dari 5 menit lalu (2008: masuk ulang lalu kirim ulang).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Format email tidak valid, atau sama dengan email akun sekarang (1001, field `new_email`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Lebih dari batas per alamat IP (1006).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia; coba lagi.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn email_change_submit(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    addr: ClientAddr,
    body: Result<Json<EmailChangeRequest>, JsonRejection>,
) -> Response {
    let started = tokio::time::Instant::now();
    let guard = state.patient_registration();
    if limited(&guard.email_change_limiter, &addr, REQUESTS_ROUTE).await {
        return fail(&state, cid, EmailChangeError::RateLimited);
    }
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let email = Sensitive::new(req.new_email);
    match use_case::submit_email_change(&deps(&state, cid, &addr), &principal, &email).await {
        Ok(()) => {
            tokio::time::sleep_until(started + guard.min_response).await;
            accepted(cid, EmailChangeState::AwaitingConfirmation)
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Menukar token tautan ubah email (US-105 AC4c, AC4d). Hanya pemilik akun yang sedang masuk di aplikasi pasien:
/// token akun lain, kedaluwarsa (24 jam), sudah dipakai, digantikan pengajuan baru, atau berbentuk salah dijawab
/// `409` `3130` yang sama dan email tidak berubah. Diterima = email diganti di latar belakang (`processing`); sesi lain
/// diakhiri dan email lama diberi tahu. Pantau dengan `GET /patient/v1/email-change-requests/latest`.
#[utoipa::path(
    post,
    path = "/patient/v1/email-change-confirmations",
    tag = "profile",
    operation_id = "email_change_confirmation_create",
    security(("bearer" = [])),
    request_body(content = EmailChangeConfirmationRequest, content_type = "application/json"),
    responses(
        (status = 202, description = "Diterima: email sedang diganti (`processing`).", body = EmailChangeAcceptedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "Tautan tidak berlaku (3130): kedaluwarsa, sudah dipakai, digantikan, milik akun lain, atau berbentuk salah. Ajukan ulang.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Badan tidak lengkap atau bertipe salah (1001).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Lebih dari batas per alamat IP (1006).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia; coba lagi.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn email_change_confirm(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    addr: ClientAddr,
    body: Result<Json<EmailChangeConfirmationRequest>, JsonRejection>,
) -> Response {
    let guard = state.patient_registration();
    if limited(
        &guard.email_change_confirm_limiter,
        &addr,
        CONFIRMATIONS_ROUTE,
    )
    .await
    {
        return fail(&state, cid, EmailChangeError::RateLimited);
    }
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let token = Sensitive::new(req.token);
    match use_case::confirm_email_change(&deps(&state, cid, &addr), &principal, &token).await {
        Ok(()) => accepted(cid, EmailChangeState::Processing),
        Err(e) => fail(&state, cid, e),
    }
}

/// Keadaan pengajuan ubah email terakhir akun pemanggil (US-105 AC4c; KEPUTUSAN-1530 sub-butir 2): `failed` berarti
/// email tidak berganti (mis. alamat keburu dipakai akun lain) dan pasien diminta mengajukan ulang. Alamat email tidak
/// ikut dijawab.
#[utoipa::path(
    get,
    path = "/patient/v1/email-change-requests/latest",
    tag = "profile",
    operation_id = "email_change_request_latest",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Keadaan pengajuan terakhir (`none` bila belum pernah).", body = EmailChangeStatusEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn email_change_status(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    addr: ClientAddr,
) -> Response {
    let r = use_case::email_change_status(&deps(&state, cid, &addr), &principal)
        .await
        .and_then(EmailChangeStatusDto::from_view);
    match r {
        Ok(d) => ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response(),
        Err(e) => fail(&state, cid, e),
    }
}

#[cfg(test)]
mod tests {
    use super::super::email::EMAIL_PATTERN;

    // trace: US-105 AC4: pola skema email baru sama dengan pola use case.
    #[test]
    fn schema_pattern_matches_use_case_email_pattern() {
        let spec = crate::app::patient_router().into_openapi();
        let json = serde_json::to_value(&spec).unwrap();
        let pattern = &json["components"]["schemas"]["EmailChangeRequest"]["properties"]["new_email"]
            ["pattern"];
        assert_eq!(pattern, EMAIL_PATTERN);
    }
}
