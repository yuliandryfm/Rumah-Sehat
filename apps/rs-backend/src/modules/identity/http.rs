//! Handler modul `identity` untuk API pasien tanpa login (`/patient/v1`): pendaftaran (F1-T50) dan kirim ulang
//! tautan verifikasi email (F1-T51). Handler membaca
//! permintaan, memanggil satu fungsi use case, dan memetakan hasil ke envelope ADR-034.

use super::error::RegistrationError;
use super::policy;
use super::rate::{Decision as PatientRateDecision, DistributedLimiter, Scope as PatientRateScope};
use super::registration::{self as use_case, NewPatientRegistration, PatientRegistrationDeps};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess, ClientAddr};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::PolicyRouter;
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, State};
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Sensitive, Uuid};
use observability::security;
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

/// ID butir persetujuan (UUID bertanda hubung); skema memuat pola yang sama dengan penguraian server.
#[derive(Deserialize, ToSchema)]
#[serde(transparent)]
#[schema(
    example = "01a2008d-7400-7000-8000-0000000000e2",
    pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
)]
pub(super) struct ConsentItemId(String);

/// Isian pendaftaran (US-101 AC1, US-104 AC2). Tanpa password: password dibuat lewat tautan aktivasi email
/// (KEPUTUSAN-303). Nama, tanggal lahir, dan jenis kelamin dibutuhkan untuk penerima layanan pemilik akun
/// (KEPUTUSAN-496).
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
    /// Nama lengkap, 1-100 karakter (huruf, spasi, titik, koma, apostrof, tanda hubung; US-105 AC1a).
    #[schema(
        example = "Siti Contoh",
        min_length = 1,
        max_length = 100,
        pattern = r"^\s*[^\W\d_](?:[^\W\d_]|[ .,'-])*\s*$"
    )]
    full_name: String,
    /// Tanggal lahir `YYYY-MM-DD`; usia minimum pemilik akun berlaku (US-105 AC1b).
    #[schema(
        example = "1990-05-17",
        format = Date,
        min_length = 10,
        max_length = 10,
        pattern = r"^[0-9]{4}-[0-9]{2}-[0-9]{2}$"
    )]
    birth_date: String,
    /// Jenis kelamin.
    #[schema(example = "female")]
    sex: SexDto,
    /// Nomor WhatsApp untuk kode masuk, wajib (CR-048 B48-T5; KEPUTUSAN-662, KEPUTUSAN-751). Hanya nomor Indonesia:
    /// awalan `+62`, `62`, atau `0`; spasi, `-`, `.`, `(`, `)` boleh; 8-13 digit sesudah kode negara; tanpa `0` sesudah
    /// `62` (ADR-032 butir 6). Belum terverifikasi: dibuktikan dengan kode WhatsApp di tautan aktivasi email. Juga
    /// menjadi nomor HP profil (KEPUTUSAN-752, task terpisah).
    #[schema(example = "0812 3456 7890", min_length = 1, max_length = 20)]
    whatsapp_phone: String,
    /// Versi teks persetujuan yang ditampilkan (`GET /patient/v1/consent-texts/current`).
    #[schema(
        example = "01a2008d-7400-7000-8000-000000000a49",
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    consent_text_version_id: String,
    /// Butir persetujuan yang dicentang; butir wajib harus ada (US-101 AC4).
    #[schema(example = json!(["01a2008d-7400-7000-8000-0000000000e2"]), min_items = 1, max_items = 20)]
    accepted_consent_item_ids: Vec<ConsentItemId>,
}

/// Jenis kelamin pemilik akun.
#[derive(Deserialize, ToSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(super) enum SexDto {
    /// Laki-laki.
    Male,
    /// Perempuan.
    Female,
}

impl SexDto {
    fn as_str(self) -> &'static str {
        match self {
            Self::Male => "male",
            Self::Female => "female",
        }
    }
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

envelope_schema!(
    /// Bentuk dokumentasi respons pendaftaran diterima (ADR-034 butir 1).
    RegistrationAcceptedEnvelope {
        data: RegistrationAcceptedDto,
        accepted
    }
);

pub(super) fn fail(state: &AppState, cid: CorrelationId, e: RegistrationError) -> Response {
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

/// Galat pembacaan badan JSON; teks galat serde tidak diteruskan (dapat memuat nilai masukan, termasuk password).
pub(super) fn body_error(e: &JsonRejection) -> RegistrationError {
    match e {
        e if crate::http_support::json_body_too_large(e) => RegistrationError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => RegistrationError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => RegistrationError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => RegistrationError::BadRequest,
    }
}

/// Pendaftaran pasien dengan email, nama, tanggal lahir, jenis kelamin, dan nomor WhatsApp (US-101 AC1–AC4, US-104
/// AC2, AC5; nomor wajib sejak CR-048 B48-T5).
/// Password tidak diminta: diatur pasien lewat tautan aktivasi di email (KEPUTUSAN-303). Respons sukses sama untuk
/// email baru dan email yang sudah terdaftar, dan ditahan sampai 900 ms sejak permintaan diterima (UP-73).
///
/// **Perubahan yang melanggar kompatibilitas klien (KEPUTUSAN-498, CR-019):** field `password` dihapus dan
/// ditolak (422); `full_name`, `birth_date`, dan `sex` wajib. Klien mobile yang masih mengirim `password` harus
/// diperbarui. **CR-048 B48-T5:** `whatsapp_phone` wajib; badan tanpa isian ini ditolak 422.
#[utoipa::path(
    post,
    path = "/patient/v1/registrations",
    tag = "registration",
    operation_id = "registration_create",
    request_body(content = RegistrationRequest, content_type = "application/json"),
    responses(
        (status = 202, description = "Diterima: periksa email (email baru maupun terdaftar, tidak dibedakan).", body = RegistrationAcceptedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "Versi teks persetujuan sudah berganti; muat ulang teks (3104).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid atau persetujuan wajib tidak dipilih.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas laju per alamat IP terlampaui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia; coba lagi.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn register(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    addr: ClientAddr,
    body: Result<Json<RegistrationRequest>, JsonRejection>,
) -> Response {
    let started = tokio::time::Instant::now();
    let guard = state.patient_registration();
    if limited(&guard.register_limiter, &addr, REGISTER_ROUTE).await {
        return fail(&state, cid, RegistrationError::RateLimited);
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
    // Butir yang bukan UUID = galat isian (422), bukan versi basi (409): bentuknya salah, bukan milik versi lain.
    let Ok(items) = req
        .accepted_consent_item_ids
        .iter()
        .map(|s| Uuid::parse_str(&s.0))
        .collect::<Result<Vec<Uuid>, _>>()
    else {
        return fail(
            &state,
            cid,
            RegistrationError::Validation(vec![FieldError::new(
                "accepted_consent_item_ids",
                "invalid_format",
                "ID butir persetujuan tidak valid",
            )]),
        );
    };
    let input = NewPatientRegistration {
        email: Sensitive::new(req.email),
        full_name: Sensitive::new(req.full_name),
        birth_date: Sensitive::new(req.birth_date),
        sex: req.sex.as_str().to_string(),
        whatsapp_phone: Sensitive::new(req.whatsapp_phone),
        consent_text_version_id: version,
        consent_item_ids: items,
    };
    let deps = PatientRegistrationDeps {
        pool: state.pool(),
        clock: state.clock(),
        drafts: state.consent_draft_policy(),
        correlation_id: cid,
        client_ip: addr.0,
        quota: guard.quota.as_ref(),
        phone_sealer: guard.phone_sealer.as_ref(),
    };
    match use_case::register_patient(&deps, &input).await {
        Ok(()) => accepted(cid, started, guard.min_response).await,
        Err(e) => fail(&state, cid, e),
    }
}

/// Jawaban seragam setelah waktu minimum (UP-73): baru, terdaftar, dan kirim ulang tidak terbedakan.
async fn accepted(
    cid: CorrelationId,
    started: tokio::time::Instant,
    floor: std::time::Duration,
) -> Response {
    tokio::time::sleep_until(started + floor).await;
    ApiSuccess(
        Success::accepted(RegistrationAcceptedDto {
            next_step: "check_email",
        })
        .with_correlation_id(cid),
    )
    .into_response()
}

/// Batas laju per sumber, per /48, dan global (terdistribusi di Valkey); penolakan pertama per jendela dicatat di
/// security log (global: peringatan tersendiri dari pembatas).
async fn limited(limiter: &DistributedLimiter, addr: &ClientAddr, route: &'static str) -> bool {
    match limiter.check(addr.0).await {
        PatientRateDecision::Allowed => false,
        PatientRateDecision::Limited { scope, first } => {
            if first && scope != PatientRateScope::Global {
                security::rate_limited(None, route);
            }
            true
        }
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
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Format email tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Lebih dari batas per alamat IP (1006).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia; coba lagi.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn resend_verification(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    addr: ClientAddr,
    body: Result<Json<ResendVerificationRequest>, JsonRejection>,
) -> Response {
    let started = tokio::time::Instant::now();
    let guard = state.patient_registration();
    if limited(&guard.resend_limiter, &addr, RESEND_ROUTE).await {
        return fail(&state, cid, RegistrationError::RateLimited);
    }
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let deps = PatientRegistrationDeps {
        pool: state.pool(),
        clock: state.clock(),
        drafts: state.consent_draft_policy(),
        correlation_id: cid,
        client_ip: addr.0,
        quota: guard.quota.as_ref(),
        phone_sealer: None,
    };
    match use_case::resend_verification(&deps, &req.email).await {
        Ok(()) => accepted(cid, started, guard.min_response).await,
        Err(e) => fail(&state, cid, e),
    }
}

#[cfg(test)]
mod tests {
    use super::super::email::EMAIL_PATTERN;

    // trace: US-101 AC1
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
