//! Handler pendaftaran mandiri tenaga kesehatan tanpa login (`POST /practitioner/v1/registrations`,
//! `openapi/nakes.json`, US-202 bagian B1). Handler membaca permintaan, memanggil satu fungsi use case, dan memetakan
//! hasil ke envelope ADR-034. Batas laju per sumber dan waktu respons minimum sama dengan pendaftaran pasien.

use super::error::RegistrationError;
use super::health_worker_registration::{self as use_case, NewHealthWorkerRegistration};
use super::http::{body_error, fail};
use super::policy;
use super::rate::{Decision, Scope};
use super::registration::PatientRegistrationDeps;
use crate::app::AppState;
use crate::http_support::{ApiSuccess, ClientAddr};
use crate::modules::practitioner::api::Profession;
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

const REGISTER_ROUTE: &str = "/practitioner/v1/registrations";

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(policy::registration(), routes!(register))
}

/// Jenis tenaga kesehatan (US-202 AC1).
#[derive(Deserialize, ToSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(super) enum ProfessionDto {
    /// Dokter.
    Doctor,
    /// Psikolog.
    Psychologist,
    /// Fisioterapis.
    Physiotherapist,
    /// Tenaga medis.
    MedicalStaff,
}

impl From<ProfessionDto> for Profession {
    fn from(v: ProfessionDto) -> Self {
        match v {
            ProfessionDto::Doctor => Self::Doctor,
            ProfessionDto::Psychologist => Self::Psychologist,
            ProfessionDto::Physiotherapist => Self::Physiotherapist,
            ProfessionDto::MedicalStaff => Self::MedicalStaff,
        }
    }
}

/// Isian pendaftaran tenaga kesehatan (US-202 AC1). Tanpa password (diatur lewat tautan aktivasi email,
/// KEPUTUSAN-303) dan tanpa berkas: foto STR, SIP, dan surat penugasan diunggah setelah login pertama dari layar status
/// (KEPUTUSAN-1742).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct HealthWorkerRegistrationRequest {
    /// Email (menjadi username). Huruf besar/kecil tidak dibedakan.
    #[schema(
        example = "dokter.contoh@example.com",
        max_length = 254,
        pattern = r"^[A-Za-z0-9_+-]+(\.[A-Za-z0-9_+-]+)*@[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?(\.[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?)+$"
    )]
    email: String,
    /// Nama lengkap, 1-100 karakter (huruf, spasi, titik, koma, apostrof, tanda hubung).
    #[schema(
        example = "dr. Siti Contoh",
        min_length = 1,
        max_length = 100,
        pattern = r"^\s*[^\W\d_](?:[^\W\d_]|[ .,'-])*\s*$"
    )]
    full_name: String,
    /// Jenis tenaga kesehatan.
    #[schema(example = "doctor")]
    profession: ProfessionDto,
    /// ID klinik penaung dari `GET /practitioner/v1/clinics`. Klinik yang tidak ada atau tidak aktif dijawab 409 `3160`
    /// yang sama.
    #[schema(
        example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b",
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    partner_id: String,
    /// Nomor WhatsApp untuk kode masuk, wajib. Hanya nomor Indonesia: awalan `+62`, `62`, atau `0`; spasi, `-`, `.`,
    /// `(`, `)` boleh; 8-13 digit sesudah kode negara (ADR-032 butir 6). Dibuktikan dengan kode WhatsApp di tautan
    /// aktivasi email.
    #[schema(example = "0812 3456 7890", min_length = 1, max_length = 20)]
    whatsapp_phone: String,
    /// Nomor STR, 1-100 karakter.
    #[schema(example = "3121100320123456", min_length = 1, max_length = 100)]
    str_number: String,
    /// Nomor SIP, 1-100 karakter.
    #[schema(example = "503/0123/SIP/2026", min_length = 1, max_length = 100)]
    sip_number: String,
    /// Tanggal berakhir SIP `YYYY-MM-DD`. SIP yang sudah berakhir (sebelum hari ini menurut WIB) ditolak 422
    /// `sip_expires_on`/`expired` "SIP sudah berakhir" (US-202 AC3).
    #[schema(
        example = "2030-12-31",
        format = Date,
        min_length = 10,
        max_length = 10,
        pattern = r"^[0-9]{4}-[0-9]{2}-[0-9]{2}$"
    )]
    sip_expires_on: String,
}

impl std::fmt::Debug for HealthWorkerRegistrationRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HealthWorkerRegistrationRequest")
            .finish_non_exhaustive()
    }
}

/// Hasil pendaftaran: sama untuk email baru dan email terdaftar.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HealthWorkerRegistrationAcceptedDto {
    /// Langkah berikutnya: periksa email (tautan aktivasi).
    #[schema(example = "check_email")]
    next_step: &'static str,
}

envelope_schema!(
    /// Bentuk dokumentasi respons pendaftaran tenaga kesehatan diterima (ADR-034 butir 1).
    HealthWorkerRegistrationAcceptedEnvelope {
        data: HealthWorkerRegistrationAcceptedDto,
        accepted
    }
);

/// Pendaftaran tenaga kesehatan atas nama klinik rekanan aktif (US-202 AC1, AC3, AC4). Akun tersimpan "Menunggu
/// verifikasi"; password dan nomor WhatsApp diatur lewat tautan aktivasi di email. Respons sukses sama untuk email
/// baru dan email yang sudah terdaftar, dan ditahan sampai 900 ms sejak permintaan diterima.
#[utoipa::path(
    post,
    path = "/practitioner/v1/registrations",
    tag = "registration",
    operation_id = "health_worker_registration_create",
    request_body(content = HealthWorkerRegistrationRequest, content_type = "application/json"),
    responses(
        (status = 202, description = "Diterima: periksa email (email baru maupun terdaftar, tidak dibedakan).", body = HealthWorkerRegistrationAcceptedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "Klinik penaung tidak ada, tidak aktif, terhapus, atau bukan klinik (`3160`, jawaban sama untuk semua kasus).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid atau SIP sudah berakhir.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas laju per alamat IP terlampaui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia; coba lagi.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn register(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    addr: ClientAddr,
    body: Result<Json<HealthWorkerRegistrationRequest>, JsonRejection>,
) -> Response {
    let started = tokio::time::Instant::now();
    let guard = state.patient_registration();
    match guard.health_worker_register_limiter.check(addr.0).await {
        Decision::Allowed => {}
        Decision::Limited { scope, first } => {
            if first && scope != Scope::Global {
                security::rate_limited(None, REGISTER_ROUTE);
            }
            return fail(&state, cid, RegistrationError::RateLimited);
        }
    }
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let Ok(partner_id) = Uuid::parse_str(&req.partner_id) else {
        return fail(
            &state,
            cid,
            RegistrationError::Validation(vec![FieldError::new(
                "partner_id",
                "invalid_format",
                "ID klinik tidak valid",
            )]),
        );
    };
    let input = NewHealthWorkerRegistration {
        email: Sensitive::new(req.email),
        full_name: Sensitive::new(req.full_name),
        profession: req.profession.into(),
        partner_id,
        whatsapp_phone: Sensitive::new(req.whatsapp_phone),
        str_number: Sensitive::new(req.str_number),
        sip_number: Sensitive::new(req.sip_number),
        sip_expires_on: req.sip_expires_on,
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
    match use_case::register_health_worker(&deps, &input).await {
        Ok(()) => {
            tokio::time::sleep_until(started + guard.min_response).await;
            ApiSuccess(
                Success::accepted(HealthWorkerRegistrationAcceptedDto {
                    next_step: "check_email",
                })
                .with_correlation_id(cid),
            )
            .into_response()
        }
        Err(e) => fail(&state, cid, e),
    }
}

#[cfg(test)]
mod tests {
    use super::super::email::EMAIL_PATTERN;

    // trace: US-202 AC1 (satu sumber aturan email)
    #[test]
    fn schema_email_pattern_matches_use_case_pattern() {
        let spec = crate::app::practitioner_router().into_openapi();
        let json = serde_json::to_value(&spec).unwrap();
        let pattern = &json["components"]["schemas"]["HealthWorkerRegistrationRequest"]["properties"]
            ["email"]["pattern"];
        assert_eq!(pattern, EMAIL_PATTERN);
    }
}
