//! Handler HR undangan peserta (US-1908 AC1b): `POST /v1/corporate/orders/{corporate_order_id}/participants/
//! {corporate_participant_id}/invitation-resends`. Kebijakan `policy::hr_invitations` (HR perusahaan Aktif). Perusahaan
//! dari keanggotaan sesi; ID bukan UUID, tidak ada, atau milik perusahaan lain = `404` `3001`. Terdaftar di harness
//! isolasi `tests/corporate_isolation.rs` (H-18). Respons `no-store`.

use super::dto::{CorporateInvitationDto, CorporateInvitationEnvelope};
use super::service;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::ErrorEnvelope;
use authz::{CorporateScope, PolicyRouter};
use axum::Extension;
use axum::extract::{Path, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::Success;
use foundation::{CorrelationId, Uuid};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(policy::hr_invitations(), routes!(resend_invitation))
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: CorporateError) -> Response {
    if let CorporateError::Internal(what) = &e {
        tracing::error!(error = *what, "corporate_invitation_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

/// Kirim ulang undangan satu peserta pesanan perusahaan Anda (US-1908 AC1b). Undangan yang masih terbuka dibatalkan
/// (tautan lamanya tidak berlaku lagi), lalu undangan baru dikirim ke email peserta di daftar pesanan. Isi email tetap
/// (tanpa teks bebas). Tanpa badan permintaan.
#[utoipa::path(
    post,
    path = "/v1/corporate/orders/{corporate_order_id}/participants/{corporate_participant_id}/invitation-resends",
    tag = "corporate-invitations",
    operation_id = "corporate_invitation_resend",
    security(("bearer" = [])),
    params(
        ("corporate_order_id" = String, Path, description = "ID pesanan (UUID)."),
        ("corporate_participant_id" = String, Path, description = "ID peserta (UUID).")
    ),
    responses(
        (status = 201, description = "Undangan baru menunggu dikirim.", body = CorporateInvitationEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pesanan atau peserta pesanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3139: undangan tidak dapat dikirim ulang (sudah diterima, masih menunggu dikirim, peserta tanpa email, atau pesanan belum/tidak lagi memenuhi syarat pengiriman).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "3138: batas kirim ulang per peserta atau per perusahaan dalam 24 jam tercapai.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia, termasuk pengaturan undangan belum lengkap.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn resend_invitation(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path((raw_order, raw_participant)): Path<(String, String)>,
) -> Response {
    let r = async {
        let order_id = Uuid::parse_str(&raw_order).map_err(|_| CorporateError::NotFound)?;
        let participant_id =
            Uuid::parse_str(&raw_participant).map_err(|_| CorporateError::NotFound)?;
        let v = service::resend(
            state.pool(),
            state.clock(),
            state.corporate_invitations().settings(),
            &scope,
            order_id,
            participant_id,
        )
        .await?;
        CorporateInvitationDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}
