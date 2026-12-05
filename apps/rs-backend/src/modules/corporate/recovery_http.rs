//! Handler publik pemulihan akses HR korporat (A32-T13a; ADR-032 butir 7.3 dan 12):
//! `POST /v1/public/corporate-access-recovery-requests` (pengajuan tanpa login, jawaban 202 seragam) dan
//! `POST /v1/public/corporate-access-recovery-cancellations` (token "Bukan saya, batalkan" di badan, bukan di
//! path/query). `PublicReason::CorporateAccessRecovery`. Urutan pengajuan: flag (mati = `404` `3001` seketika,
//! tidak bergantung akun; KEPUTUSAN-937), batas laju, lalu isian; semua jawaban pengajuan sesudah flag (sukses
//! dan galat) ditahan sampai waktu minimum yang sama (KEPUTUSAN-915). Badan dibatasi 16 KiB per rute, bukan
//! 2 MiB bawaan (KEPUTUSAN-938); Caddy di depan API tetap memakai batasnya sendiri. Teks galat pustaka tidak
//! diteruskan karena isian memuat email dan nama.

use super::policy;
use super::recovery_domain::ReasonCode;
use super::recovery_service::{
    self as service, CorporateRecoveryServices, Ctx, PublicSubmission, RecoveryError, TOKEN_CHARS,
};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess, ClientAddr};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use crate::rate_limit::{RateLimiter, Verdict};
use authz::PolicyRouter;
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, Json, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Sensitive};
use observability::security;
use serde::{Deserialize, Serialize};
use std::fmt;
use tokio::time::Instant;
use utoipa::ToSchema;
use utoipa_axum::router::UtoipaMethodRouterExt as _;
use utoipa_axum::routes;

const SUBMIT_ROUTE: &str = "/v1/public/corporate-access-recovery-requests";
const CANCEL_ROUTE: &str = "/v1/public/corporate-access-recovery-cancellations";

/// Pesan seragam pengajuan (TD-243: tanpa janji waktu sampai P32-9 dijawab).
pub(super) const UNIFORM_MESSAGE: &str = "Permintaan diterima. Bila email terdaftar sebagai akun HR, \
pemberitahuan dikirim ke email tersebut dan Layanan Pelanggan akan menghubungi Anda untuk verifikasi.";

/// Batas badan permintaan dua rute publik ini (rancangan §3.1: isian paling besar email 254, nama 120, dan
/// keterangan 500 karakter, atau token 43 karakter; KEPUTUSAN-938). Lebih besar = `413` `1005`.
pub(super) const BODY_LIMIT_BYTES: usize = 16 * 1024;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(
            policy::access_recovery(),
            routes!(submit_access_recovery).layer(DefaultBodyLimit::max(BODY_LIMIT_BYTES)),
        )
        .routes(
            policy::access_recovery(),
            routes!(cancel_access_recovery).layer(DefaultBodyLimit::max(BODY_LIMIT_BYTES)),
        )
}

/// Isian pengajuan pemulihan akses HR.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct AccessRecoveryRequest {
    /// Email akun HR yang tidak dapat masuk.
    #[schema(example = "hr@perusahaan.example", min_length = 5, max_length = 254)]
    email: String,
    /// Nama pemohon (maks 120 karakter).
    #[schema(example = "Nama HR Sintetis", min_length = 1, max_length = 120)]
    requester_name: String,
    /// Alasan: `lost_number` (nomor WhatsApp hilang), `changed_number` (nomor berganti), `other`.
    #[schema(
        example = "lost_number",
        pattern = "^(lost_number|changed_number|other)$"
    )]
    reason_code: String,
    /// Keterangan tambahan (opsional, maks 500 karakter).
    #[schema(max_length = 500)]
    note: Option<String>,
}

impl fmt::Debug for AccessRecoveryRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccessRecoveryRequest")
            .finish_non_exhaustive()
    }
}

/// Isian pembatalan dengan token dari email.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct AccessRecoveryCancellationRequest {
    /// Token dari tautan email (base64url, 43 karakter).
    #[schema(min_length = 43, max_length = 43, pattern = "^[A-Za-z0-9_-]{43}$")]
    token: String,
}

impl fmt::Debug for AccessRecoveryCancellationRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessRecoveryCancellationRequest(..)")
    }
}

/// Jawaban seragam pengajuan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AccessRecoveryAcceptedDto {
    /// Selalu `processing`, juga untuk email yang tidak terdaftar (anti-enumerasi).
    #[schema(example = "processing")]
    status: &'static str,
    message: &'static str,
}

envelope_schema!(
    /// Bentuk dokumentasi respons pengajuan.
    AccessRecoveryAcceptedEnvelope {
        data: AccessRecoveryAcceptedDto,
        accepted
    }
);

/// Hasil pembatalan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AccessRecoveryCancelledDto {
    #[schema(example = "cancelled")]
    status: &'static str,
}

envelope_schema!(
    /// Bentuk dokumentasi respons pembatalan.
    AccessRecoveryCancelledEnvelope {
        data: AccessRecoveryCancelledDto
    }
);

fn body_error(e: &JsonRejection) -> RecoveryError {
    match e {
        e if crate::http_support::json_body_too_large(e) => RecoveryError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => RecoveryError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => RecoveryError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => RecoveryError::BadRequest,
    }
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: RecoveryError) -> Response {
    if let RecoveryError::Internal(what) = &e {
        tracing::error!(error = *what, "corporate_recovery_public_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn limited(limiter: &RateLimiter, addr: &ClientAddr, route: &'static str) -> bool {
    if let Verdict::Limited { first } = limiter.check(addr.0) {
        if first {
            security::rate_limited(None, route);
        }
        return true;
    }
    false
}

/// Mencatat satu token gagal pada anggaran global kegagalan pembatalan; `true` bila anggaran terlampaui.
fn failure_budget_spent(services: &CorporateRecoveryServices) -> bool {
    if let Verdict::Limited { first } = services.cancel_failure_limiter.check(None) {
        if first {
            security::rate_limited(None, CANCEL_ROUTE);
        }
        return true;
    }
    false
}

fn to_input(req: AccessRecoveryRequest) -> Result<PublicSubmission, RecoveryError> {
    let reason = ReasonCode::parse(req.reason_code.trim()).ok_or_else(|| {
        RecoveryError::Validation(vec![FieldError::new(
            "reason_code",
            "invalid",
            "Alasan tidak dikenal",
        )])
    })?;
    Ok(PublicSubmission {
        email: Sensitive::new(req.email),
        requester_name: Sensitive::new(req.requester_name),
        reason,
        note: req.note.map(Sensitive::new),
    })
}

/// Pengajuan pemulihan akses HR tanpa login (ADR-032 butir 7.3). Jawaban `202` sama untuk email terdaftar dan
/// tidak terdaftar, akun yang tidak memenuhi syarat, dan kuota habis, dengan waktu respons yang disamakan.
#[utoipa::path(
    post,
    path = "/v1/public/corporate-access-recovery-requests",
    tag = "corporate-access-recovery",
    operation_id = "corporate_access_recovery_submit",
    request_body(content = AccessRecoveryRequest, content_type = "application/json"),
    responses(
        (status = 202, description = "Permintaan diterima; jawaban sama untuk email terdaftar maupun tidak.", body = AccessRecoveryAcceptedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: layanan pemulihan akses belum tersedia.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 16.384 byte (KEPUTUSAN-938).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid per field.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas laju terlampaui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn submit_access_recovery(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    addr: ClientAddr,
    body: Result<Json<AccessRecoveryRequest>, JsonRejection>,
) -> Response {
    let started = Instant::now();
    let Some(services) = state.corporate_recovery() else {
        return fail(&state, cid, RecoveryError::Unavailable);
    };
    // Flag mati = fitur belum tersedia: 404 `3001` seketika, sebelum batas laju dan isian (KEPUTUSAN-937). Tidak
    // ada percabangan akun, jadi tidak perlu ditahan sampai waktu minimum.
    if !services.enabled {
        return fail(&state, cid, RecoveryError::NotFound);
    }
    if limited(&services.submit_limiter, &addr, SUBMIT_ROUTE) {
        return fail(&state, cid, RecoveryError::RateLimited);
    }
    let result = match body {
        Err(e) => Err(body_error(&e)),
        Ok(Json(req)) => match to_input(req) {
            Err(e) => Err(e),
            Ok(input) => {
                let ctx = Ctx {
                    pool: state.pool(),
                    clock: state.clock(),
                    services,
                    correlation_id: cid,
                    client_ip: addr.0,
                };
                service::submit_public(&ctx, &input).await
            }
        },
    };
    // Semua jawaban, termasuk galat, ditahan sampai waktu minimum yang sama (KEPUTUSAN-915).
    tokio::time::sleep_until(started + services.min_response).await;
    match result {
        Ok(()) => no_store(
            ApiSuccess(
                Success::accepted(AccessRecoveryAcceptedDto {
                    status: "processing",
                    message: UNIFORM_MESSAGE,
                })
                .with_correlation_id(cid),
            )
            .into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// "Bukan saya, batalkan": pemilik akun membatalkan permintaan pemulihan dengan token dari email. Token tidak
/// dikenal, bekas, kedaluwarsa, atau permintaan yang sudah final dijawab `404` `3001` yang sama.
#[utoipa::path(
    post,
    path = "/v1/public/corporate-access-recovery-cancellations",
    tag = "corporate-access-recovery",
    operation_id = "corporate_access_recovery_cancel_with_token",
    request_body(content = AccessRecoveryCancellationRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Permintaan dibatalkan.", body = AccessRecoveryCancelledEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: token tidak dikenal, sudah dipakai, kedaluwarsa, atau permintaan sudah selesai.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 16.384 byte (KEPUTUSAN-938).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak lengkap atau bertipe salah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas laju terlampaui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn cancel_access_recovery(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    addr: ClientAddr,
    body: Result<Json<AccessRecoveryCancellationRequest>, JsonRejection>,
) -> Response {
    let Some(services) = state.corporate_recovery() else {
        return fail(&state, cid, RecoveryError::Unavailable);
    };
    if limited(&services.cancel_limiter, &addr, CANCEL_ROUTE) {
        return fail(&state, cid, RecoveryError::RateLimited);
    }
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let token = Sensitive::new(req.token);
    debug_assert_eq!(TOKEN_CHARS, 43);
    let ctx = Ctx {
        pool: state.pool(),
        clock: state.clock(),
        services,
        correlation_id: cid,
        client_ip: addr.0,
    };
    match service::cancel_with_token(&ctx, &token).await {
        // Token gagal dihitung ke anggaran global khusus kegagalan (KEPUTUSAN-936): melewati anggaran = 429,
        // sedangkan token sah tidak pernah ditolak karena banjir token palsu dari sumber lain.
        Err(RecoveryError::NotFound) if failure_budget_spent(services) => {
            fail(&state, cid, RecoveryError::RateLimited)
        }
        Ok(()) => no_store(
            ApiSuccess(
                Success::ok(AccessRecoveryCancelledDto {
                    status: "cancelled",
                })
                .with_correlation_id(cid),
            )
            .into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}
