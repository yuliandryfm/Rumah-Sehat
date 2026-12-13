//! Handler persetujuan ulang pasien atas versi teks yang berlaku (`POST /patient/v1/consents`, US-104 AC4,
//! TD-689). Rute berkebijakan pasien (`policy.rs`); token, status akun, dan sesi ditegakkan middleware crate
//! `authz` sebelum handler. Handler hanya mengurai DTO, memanggil satu fungsi service, dan memetakan hasil ke
//! envelope ADR-034.

use super::error::ConsentGrantError;
use super::grant_service::{self as svc, CONSENT_ITEMS_MAX, GrantCtx, Granted};
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(policy::consent_grant(), routes!(grant_current_consent))
}

/// ID butir persetujuan (UUID bertanda hubung).
#[derive(Deserialize, ToSchema)]
#[serde(transparent)]
#[schema(
    example = "01a2008d-7400-7000-8000-000000000a4a",
    pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
)]
pub(super) struct ConsentItemRef(String);

/// Persetujuan atas versi teks yang berlaku (US-104 AC4). Kirim versi dan butir yang ditampilkan dari
/// `GET /patient/v1/consent-texts/current`; butir wajib harus ikut dipilih.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ConsentGrantRequest {
    /// `consent_text_version_id` dari `GET /patient/v1/consent-texts/current`.
    #[schema(
        example = "01a2008d-7400-7000-8000-000000000a49",
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    consent_text_version_id: String,
    /// Butir yang dicentang pasien; butir wajib (`is_required`) harus ada.
    #[schema(min_items = 1, max_items = 20)]
    accepted_consent_item_ids: Vec<ConsentItemRef>,
}

/// Hasil persetujuan atas versi yang berlaku.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ConsentGrantDto {
    /// Versi teks yang disetujui (versi yang berlaku).
    #[schema(example = "01a2008d-7400-7000-8000-000000000a49")]
    consent_text_version_id: String,
    /// Semua butir versi ini yang kini disetujui pasien, urut tampilan (termasuk yang sudah disetujui sebelumnya).
    #[schema(example = json!(["01a2008d-7400-7000-8000-000000000a4a"]))]
    granted_consent_item_ids: Vec<String>,
    /// Jumlah butir yang baru dicatat oleh permintaan ini. `0` = semua butir terpilih sudah disetujui sebelumnya
    /// (permintaan ulang tidak menulis apa pun).
    #[schema(example = 1, minimum = 0)]
    newly_recorded_count: u32,
}

impl From<Granted> for ConsentGrantDto {
    fn from(g: Granted) -> Self {
        Self {
            consent_text_version_id: g.version_id.to_string(),
            granted_consent_item_ids: g.granted_item_ids.iter().map(Uuid::to_string).collect(),
            newly_recorded_count: u32::try_from(g.recorded).unwrap_or(u32::MAX),
        }
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons persetujuan ulang (ADR-034 butir 1).
    ConsentGrantEnvelope {
        data: ConsentGrantDto
    }
);

fn fail(state: &AppState, cid: CorrelationId, e: ConsentGrantError) -> Response {
    if let ConsentGrantError::Internal(what) = &e {
        tracing::error!(error = *what, "consent_grant_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

fn body_error(e: &JsonRejection) -> ConsentGrantError {
    match e {
        e if crate::http_support::json_body_too_large(e) => ConsentGrantError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => ConsentGrantError::UnsupportedMediaType,
        // Teks galat serde tidak diteruskan.
        JsonRejection::JsonDataError(_) => ConsentGrantError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => ConsentGrantError::BadRequest,
    }
}

fn parse(req: &ConsentGrantRequest) -> Result<(Uuid, Vec<Uuid>), ConsentGrantError> {
    let mut errors = Vec::new();
    let version = Uuid::parse_str(&req.consent_text_version_id).ok();
    if version.is_none() {
        errors.push(FieldError::new(
            "consent_text_version_id",
            "invalid_format",
            "ID tidak valid",
        ));
    }
    // Butir yang bukan UUID = galat isian (422), bukan versi basi (409).
    let items = if req.accepted_consent_item_ids.len() > CONSENT_ITEMS_MAX {
        errors.push(FieldError::new(
            "accepted_consent_item_ids",
            "invalid",
            "Terlalu banyak butir persetujuan",
        ));
        None
    } else {
        let parsed = req
            .accepted_consent_item_ids
            .iter()
            .map(|s| Uuid::parse_str(&s.0))
            .collect::<Result<Vec<Uuid>, _>>()
            .ok();
        if parsed.is_none() {
            errors.push(FieldError::new(
                "accepted_consent_item_ids",
                "invalid_format",
                "ID butir persetujuan tidak valid",
            ));
        }
        parsed
    };
    match (version, items) {
        (Some(v), Some(i)) if errors.is_empty() => Ok((v, i)),
        _ => Err(ConsentGrantError::Validation(errors)),
    }
}

/// Menyetujui versi teks persetujuan pemrosesan data yang berlaku (US-104 AC4): dipakai aplikasi bila
/// `consent_text_version_id` di `GET /patient/v1/consents` berbeda dari `GET /patient/v1/consent-texts/current`.
/// Bukti per butir (versi, butir, waktu server, kanal `patient_app`) dan event audit E-13 ditulis bersama.
/// Idempoten: butir yang sudah disetujui pada versi itu tidak dicatat ulang (`newly_recorded_count` = 0).
/// Penarikan persetujuan tidak lewat endpoint ini.
#[utoipa::path(
    post,
    path = "/patient/v1/consents",
    tag = "consent",
    operation_id = "consent_grant_current",
    security(("bearer" = [])),
    request_body(content = ConsentGrantRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Persetujuan atas versi yang berlaku tercatat (atau sudah tercatat sebelumnya).", body = ConsentGrantEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau dari realm lain, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun belum memiliki data pasien.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "Versi teks persetujuan sudah berganti, atau ada butir yang bukan milik versi berlaku (3104): muat ulang teks lalu setujui lagi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid, terlalu banyak butir, atau butir wajib tidak dipilih (`consent_required`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Belum ada versi teks yang berlaku atau layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn grant_current_consent(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<ConsentGrantRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let (version, items) = match parse(&req) {
        Ok(v) => v,
        Err(e) => return fail(&state, cid, e),
    };
    let ctx = GrantCtx {
        pool: state.pool(),
        clock: state.clock(),
        drafts: state.consent_draft_policy(),
    };
    match svc::grant_current(&ctx, &principal, version, items).await {
        Ok(g) => ApiSuccess(Success::ok(ConsentGrantDto::from(g)).with_correlation_id(cid))
            .into_response(),
        Err(e) => fail(&state, cid, e),
    }
}
