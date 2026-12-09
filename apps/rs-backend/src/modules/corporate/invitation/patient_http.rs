//! Handler peserta atas undangan perusahaan (US-1908 AC2-AC6), realm `pasien`: `POST /patient/v1/corporate-invitation-
//! previews|acceptances|declines`. Token di badan permintaan (bukan URL, tidak pernah ke log). Kebijakan
//! `policy::patient_invitations`. Respons `no-store`.

use super::dto::{
    CorporateInvitationAnswerDto, CorporateInvitationAnswerEnvelope, CorporateInvitationPreviewDto,
    CorporateInvitationPreviewEnvelope, CorporateInvitationTokenRequest,
};
use super::patient::{self, Answer};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::ErrorEnvelope;
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Sensitive};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::patient_invitations(), routes!(preview_invitation))
        .routes(policy::patient_invitations(), routes!(accept_invitation))
        .routes(policy::patient_invitations(), routes!(decline_invitation))
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: CorporateError) -> Response {
    if let CorporateError::Internal(what) = &e {
        tracing::error!(error = *what, "corporate_invitation_patient_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn body_error(e: &JsonRejection) -> CorporateError {
    match e {
        e if crate::http_support::json_body_too_large(e) => CorporateError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => CorporateError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => CorporateError::Validation(vec![FieldError::new(
            "token",
            "invalid_format",
            "Token undangan wajib diisi",
        )]),
        _ => CorporateError::BadRequest,
    }
}

fn token_of(
    body: Result<Json<CorporateInvitationTokenRequest>, JsonRejection>,
) -> Result<Sensitive<String>, CorporateError> {
    let Json(req) = body.map_err(|e| body_error(&e))?;
    Ok(Sensitive::new(req.token))
}

/// Pratinjau undangan perusahaan dari tautan email, sesudah login (AC2): nama perusahaan dan layanan, tanpa efek. Token
/// tidak dikenal, sudah dipakai, dibatalkan, kedaluwarsa, atau pesanan tidak lagi memenuhi syarat dijawab `3136` yang
/// sama tanpa nama perusahaan (AC5). Email akun berbeda dari email undangan = `3137` (AC4).
#[utoipa::path(
    post,
    path = "/patient/v1/corporate-invitation-previews",
    tag = "corporate-invitation",
    operation_id = "corporate_invitation_preview",
    security(("bearer" = [])),
    request_body(content = CorporateInvitationTokenRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Undangan sah untuk akun ini.", body = CorporateInvitationPreviewEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3136: undangan tidak berlaku. 3137: undangan dikirim ke email lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Token tidak diisi atau bertipe salah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas penggunaan tercapai (1006).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn preview_invitation(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<CorporateInvitationTokenRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let token = token_of(body)?;
        let v = patient::preview(
            state.pool(),
            state.clock(),
            state.corporate_invitations(),
            &principal,
            &token,
        )
        .await?;
        CorporateInvitationPreviewDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

async fn answer(
    state: &AppState,
    cid: CorrelationId,
    principal: &Principal,
    body: Result<Json<CorporateInvitationTokenRequest>, JsonRejection>,
    a: Answer,
    decision: &'static str,
) -> Response {
    let r = async {
        let token = token_of(body)?;
        patient::answer(
            state.pool(),
            state.clock(),
            state.corporate_invitations(),
            principal,
            &token,
            a,
        )
        .await
    }
    .await;
    match r {
        Ok(()) => no_store(
            ApiSuccess(
                Success::ok(CorporateInvitationAnswerDto::new(decision)).with_correlation_id(cid),
            )
            .into_response(),
        ),
        Err(e) => fail(state, cid, e),
    }
}

/// Terima undangan (AC3): akun pasien ini tertaut ke peserta pesanan perusahaan, sehingga layanan dapat dijadwalkan.
/// Penautan hanya lewat aksi ini. Akun tanpa data pasien = `404`.
#[utoipa::path(
    post,
    path = "/patient/v1/corporate-invitation-acceptances",
    tag = "corporate-invitation",
    operation_id = "corporate_invitation_accept",
    security(("bearer" = [])),
    request_body(content = CorporateInvitationTokenRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Undangan diterima; akun tertaut.", body = CorporateInvitationAnswerEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun belum memiliki data pasien.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3136: undangan tidak berlaku (termasuk sudah dijawab). 3137: undangan dikirim ke email lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Token tidak diisi atau bertipe salah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas penggunaan tercapai (1006).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn accept_invitation(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<CorporateInvitationTokenRequest>, JsonRejection>,
) -> Response {
    answer(&state, cid, &principal, body, Answer::Accept, "accepted").await
}

/// Tolak undangan (AC6): tanpa alasan dan tanpa penautan; HR melihat status Ditolak.
#[utoipa::path(
    post,
    path = "/patient/v1/corporate-invitation-declines",
    tag = "corporate-invitation",
    operation_id = "corporate_invitation_decline",
    security(("bearer" = [])),
    request_body(content = CorporateInvitationTokenRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Undangan ditolak.", body = CorporateInvitationAnswerEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3136: undangan tidak berlaku (termasuk sudah dijawab). 3137: undangan dikirim ke email lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Token tidak diisi atau bertipe salah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas penggunaan tercapai (1006).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn decline_invitation(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<CorporateInvitationTokenRequest>, JsonRejection>,
) -> Response {
    answer(&state, cid, &principal, body, Answer::Decline, "declined").await
}
