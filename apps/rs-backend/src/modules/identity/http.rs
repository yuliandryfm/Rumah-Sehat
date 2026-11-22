//! Handler modul `identity` untuk API pasien tanpa login (`/patient/v1`): pendaftaran (F1-T50) dan kirim ulang
//! tautan verifikasi email (F1-T51). Handler membaca
//! permintaan, memanggil satu fungsi use case, dan memetakan hasil ke envelope ADR-023.

use super::error::RegistrationError;
use super::policy;
use super::registration::RegistrationInput;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess, ClientAddr};
use crate::openapi::ErrorEnvelope;
use audit::{AuditContext, Source, SourceComponent};
use authz::PolicyRouter;
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, State};
use axum::http::HeaderMap;
use axum::http::header::USER_AGENT;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Sensitive, Uuid};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::routes;

const REGISTER_ROUTE: &str = "/patient/v1/registrations";
const RESEND_ROUTE: &str = "/patient/v1/email-verifications";

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::registration(), routes!(register))
        .routes(policy::registration(), routes!(resend_verification))
}

/// Permintaan kirim ulang tautan verifikasi email (US-101 AC2b).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ResendVerificationRequest {
    /// Email akun. Huruf besar/kecil tidak dibedakan.
    #[schema(
        example = "pasien.contoh@example.com",
        max_length = 254,
        pattern = r"^[A-Za-z0-9_+-]+(\.[A-Za-z0-9_+-]+)*@[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?(\.[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?)+$"
    )]
    email: String,
}

impl std::fmt::Debug for ResendVerificationRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResendVerificationRequest")
            .finish_non_exhaustive()
    }
}

/// Isian pendaftaran (US-101 AC1, US-104 AC2).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RegistrationRequest {
    /// Email (menjadi username). Huruf besar/kecil tidak dibedakan.
    #[schema(
        example = "pasien.contoh@example.com",
        max_length = 254,
        pattern = r"^[A-Za-z0-9_+-]+(\.[A-Za-z0-9_+-]+)*@[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?(\.[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?)+$"
    )]
    email: String,
    /// Password 8–128 karakter, semua karakter boleh, tidak sama dengan email (NFR-SEC-03).
    #[schema(example = "kata-sandi-contoh-panjang", min_length = 8, max_length = 128, format = Password)]
    password: String,
    /// Versi teks persetujuan yang ditampilkan (`GET /patient/v1/consent-texts/current`).
    #[schema(
        example = "01a2008d-7400-7000-8000-000000000a49",
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    consent_text_version_id: String,
    /// Butir persetujuan yang dicentang; butir wajib harus ada (US-101 AC4).
    #[schema(example = json!(["01a2008d-7400-7000-8000-0000000000e2"]), min_items = 1, max_items = 20)]
    accepted_consent_item_ids: Vec<String>,
}

impl std::fmt::Debug for RegistrationRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegistrationRequest")
            .finish_non_exhaustive()
    }
}

/// Hasil pendaftaran: sama untuk email baru dan email terdaftar (US-101 AC3).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct RegistrationAcceptedDto {
    /// Langkah berikutnya: periksa email (tautan verifikasi atau petunjuk masuk).
    #[schema(example = "check_email")]
    next_step: &'static str,
}

/// Bentuk dokumentasi respons pendaftaran diterima (ADR-023 butir 1).
#[derive(ToSchema)]
#[allow(dead_code)] // hanya untuk pembangkitan skema
pub(super) struct RegistrationAcceptedEnvelope {
    #[schema(example = "2020000")]
    response_code: String,
    #[schema(example = "Diterima untuk diproses")]
    response_description: String,
    data: RegistrationAcceptedDto,
    #[schema(nullable = false)]
    correlation_id: Option<String>,
}

pub(super) fn audit_context(
    cid: CorrelationId,
    addr: ClientAddr,
    headers: &HeaderMap,
) -> AuditContext {
    let mut source = Source::component(SourceComponent::PatientApp);
    if let Some(ip) = addr.0 {
        source = source.ip(ip);
    }
    if let Some(ua) = headers.get(USER_AGENT).and_then(|v| v.to_str().ok()) {
        source = source.user_agent(ua);
    }
    AuditContext::new(cid, source)
}

pub(super) fn fail(state: &AppState, cid: CorrelationId, e: RegistrationError) -> Response {
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

/// Galat pembacaan badan JSON; teks galat serde tidak diteruskan (dapat memuat nilai masukan, termasuk password).
pub(super) fn body_error(e: &JsonRejection) -> RegistrationError {
    match e {
        JsonRejection::MissingJsonContentType(_) => RegistrationError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => RegistrationError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => RegistrationError::BadRequest,
    }
}

/// Pendaftaran pasien dengan email dan password (US-101 AC1–AC4, US-104 AC2, AC5). Respons sukses sama untuk
/// email baru dan email yang sudah terdaftar, dan ditahan sampai 900 ms sejak permintaan diterima (UP-73).
#[utoipa::path(
    post,
    path = "/patient/v1/registrations",
    tag = "registration",
    operation_id = "registration_create",
    request_body(content = RegistrationRequest, content_type = "application/json"),
    responses(
        (status = 202, description = "Diterima: periksa email (email baru maupun terdaftar, tidak dibedakan).", body = RegistrationAcceptedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 409, description = "Versi teks persetujuan sudah berganti; muat ulang teks (4090104).", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 422, description = "Isian tidak valid atau persetujuan wajib tidak dipilih.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 429, description = "Batas laju per alamat IP terlampaui.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 503, description = "Layanan tidak tersedia; coba lagi.", body = ErrorEnvelope, content_type = "application/problem+json")
    )
)]
async fn register(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    addr: ClientAddr,
    headers: HeaderMap,
    body: Result<Json<RegistrationRequest>, JsonRejection>,
) -> Response {
    let started = tokio::time::Instant::now();
    let registration = state.registration();
    if let Err(e) = registration.check_ip(addr.0, REGISTER_ROUTE) {
        return fail(&state, cid, e);
    }
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let Ok(version) = Uuid::parse_str(&req.consent_text_version_id) else {
        return fail(
            &state,
            cid,
            RegistrationError::Validation(vec![FieldError::new(
                "consent_text_version_id",
                "invalid_format",
                "ID tidak valid",
            )]),
        );
    };
    // Butir yang bukan UUID tidak mungkin milik versi berlaku: sama dengan butir asing (muat ulang teks).
    let Ok(items) = req
        .accepted_consent_item_ids
        .iter()
        .map(|s| Uuid::parse_str(s))
        .collect::<Result<Vec<Uuid>, _>>()
    else {
        return fail(&state, cid, RegistrationError::ConsentOutdated);
    };
    let input = RegistrationInput {
        email: req.email,
        password: Sensitive::new(req.password),
        consent_text_version_id: version,
        accepted_consent_item_ids: items,
    };
    let ctx = audit_context(cid, addr, &headers);
    match registration
        .register(input, ctx, cid.as_uuid(), started)
        .await
    {
        Ok(()) => ApiSuccess(
            Success::accepted(RegistrationAcceptedDto {
                next_step: "check_email",
            })
            .with_correlation_id(cid),
        )
        .into_response(),
        Err(e) => fail(&state, cid, e),
    }
}

/// Kirim ulang tautan verifikasi email (US-101 AC2b). Respons sama untuk email terdaftar atau tidak; email hanya
/// dikirim bila akun ada dan belum terverifikasi, paling banyak 1 kali per 60 detik dan 5 kali per 60 menit per
/// alamat. Tautan berlaku 24 jam (AC2).
#[utoipa::path(
    post,
    path = "/patient/v1/email-verifications",
    tag = "registration",
    operation_id = "email_verification_resend",
    request_body(content = ResendVerificationRequest, content_type = "application/json"),
    responses(
        (status = 202, description = "Diterima: periksa email (sama untuk email terdaftar atau tidak).", body = RegistrationAcceptedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 422, description = "Format email tidak valid.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 429, description = "Lebih dari batas per alamat IP (4290001).", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 503, description = "Layanan tidak tersedia; coba lagi.", body = ErrorEnvelope, content_type = "application/problem+json")
    )
)]
async fn resend_verification(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    addr: ClientAddr,
    body: Result<Json<ResendVerificationRequest>, JsonRejection>,
) -> Response {
    let started = tokio::time::Instant::now();
    let registration = state.registration();
    if let Err(e) = registration.check_resend_ip(addr.0, RESEND_ROUTE) {
        return fail(&state, cid, e);
    }
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    match registration.resend_verification(&req.email, started).await {
        Ok(()) => ApiSuccess(
            Success::accepted(RegistrationAcceptedDto {
                next_step: "check_email",
            })
            .with_correlation_id(cid),
        )
        .into_response(),
        Err(e) => fail(&state, cid, e),
    }
}

#[cfg(test)]
mod tests {
    use crate::modules::identity::registration::EMAIL_PATTERN;

    #[test]
    fn schema_pattern_matches_use_case_email_pattern() {
        // Pola di anotasi skema harus sama persis dengan pola use case (satu sumber aturan email).
        let spec = crate::app::patient_router().into_openapi();
        let json = serde_json::to_value(&spec).unwrap();
        let pattern =
            &json["components"]["schemas"]["RegistrationRequest"]["properties"]["email"]["pattern"];
        assert_eq!(pattern, EMAIL_PATTERN);
        let resend = &json["components"]["schemas"]["ResendVerificationRequest"]["properties"]["email"]
            ["pattern"];
        assert_eq!(resend, EMAIL_PATTERN);
    }
}
