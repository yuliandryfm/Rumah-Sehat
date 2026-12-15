//! Handler keadaan persetujuan pasien (`GET /patient/v1/consent-status`) dan teks versi terjadwal berikutnya
//! (`GET /patient/v1/consent-texts/upcoming`); US-104 AC4, TD-709. Rute berkebijakan (`policy.rs`); token, status
//! akun, dan sesi ditegakkan middleware crate `authz` sebelum handler. Handler hanya memanggil satu fungsi service
//! dan memetakan hasil ke envelope ADR-034. Keadaan persetujuan tidak boleh disimpan cache (data pribadi).

use super::error::RequestError;
use super::http::{ConsentTextDto, ConsentTextEnvelope};
use super::policy;
use super::status_service::{self as svc, ConsentStatusView, VersionSummary};
use super::withdraw_http::ProcessingStatusDto;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::State;
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::Success;
use foundation::CorrelationId;
use serde::Serialize;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::own_consent_status(), routes!(own_consent_status))
        .routes(
            policy::upcoming_consent_text(),
            routes!(upcoming_consent_text),
        )
}

/// Ringkasan satu versi teks persetujuan (tanpa isi).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ConsentVersionSummaryDto {
    #[schema(example = "01a2008d-7400-7000-8000-000000000a49")]
    consent_text_version_id: String,
    #[schema(example = "0.1-draf")]
    version_label: String,
    #[schema(format = DateTime, example = "2027-04-01T00:00:00Z")]
    effective_from: String,
}

impl ConsentVersionSummaryDto {
    fn from_summary(v: VersionSummary) -> Result<Self, time::error::Format> {
        Ok(Self {
            consent_text_version_id: v.version_id.hyphenated().to_string(),
            version_label: v.version_label,
            effective_from: v.effective_from.format(&Rfc3339)?,
        })
    }
}

/// Keadaan persetujuan pasien akun pemanggil untuk banner aplikasi (wireframe A13 layar 5).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ConsentStateDto {
    processing_status: ProcessingStatusDto,
    /// Versi teks pemrosesan data yang berlaku sekarang (jam server).
    current_version: ConsentVersionSummaryDto,
    /// `true` bila semua butir wajib versi berlaku sudah disetujui dan tidak ditarik. `false` = aplikasi meminta
    /// pasien membaca dan menyetujui versi berlaku (`GET /patient/v1/consent-texts/current`, lalu
    /// `POST /patient/v1/consents`) sebelum membuat pesanan baru (US-104 AC4, AC5).
    current_version_accepted: bool,
    /// Versi terjadwal berikutnya yang sudah terbit, beserta tanggal berlakunya: aplikasi menampilkan pemberitahuan
    /// "Teks persetujuan akan diperbarui" sebelum tanggal itu (US-104 AC4); isi lengkap lewat
    /// `GET /patient/v1/consent-texts/upcoming`. `null` bila tidak ada.
    #[schema(required)]
    upcoming_version: Option<ConsentVersionSummaryDto>,
}

impl ConsentStateDto {
    fn from_view(v: ConsentStatusView) -> Result<Self, time::error::Format> {
        Ok(Self {
            processing_status: v.processing_status.into(),
            current_version: ConsentVersionSummaryDto::from_summary(v.current)?,
            current_version_accepted: v.current_accepted,
            upcoming_version: v
                .upcoming
                .map(ConsentVersionSummaryDto::from_summary)
                .transpose()?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons keadaan persetujuan (ADR-034 butir 1); isi sebenarnya `envelope::Success`.
    ConsentStateEnvelope {
        data: ConsentStateDto
    }
);

fn fail(state: &AppState, cid: CorrelationId, e: RequestError) -> Response {
    // Hanya nama bagian: tanpa ID pasien atau versi di log.
    if let RequestError::Internal(what) = &e {
        tracing::error!(error = *what, "consent_status_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

/// Keadaan persetujuan pasien akun pemanggil (US-104 AC4, TD-709): status pemrosesan data, versi teks yang berlaku
/// dan apakah sudah disetujui, serta versi terjadwal berikutnya beserta tanggal berlakunya. Subjek selalu akun
/// pemanggil (tanpa ID di path, KU-03).
#[utoipa::path(
    get,
    path = "/patient/v1/consent-status",
    tag = "consent",
    operation_id = "consent_status_own",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Keadaan persetujuan milik pemanggil.", body = ConsentStateEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau bukan realm pasien, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun belum memiliki data pasien.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Belum ada versi teks yang berlaku atau layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn own_consent_status(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = svc::own_status(
        state.pool(),
        state.clock(),
        state.consent_draft_policy(),
        &principal,
    )
    .await
    .and_then(|v| {
        ConsentStateDto::from_view(v)
            .map_err(|_| RequestError::Internal("consent_status_timestamp_format"))
    });
    match r {
        Ok(d) => {
            let mut resp = ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response();
            resp.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            resp
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Teks lengkap versi persetujuan pemrosesan data terjadwal berikutnya, untuk "Baca perubahan" sebelum tanggal
/// berlakunya (US-104 AC4, Pasal 21 ayat (2) UU PDP). Bentuk sama dengan `GET /patient/v1/consent-texts/current`.
#[utoipa::path(
    get,
    path = "/patient/v1/consent-texts/upcoming",
    tag = "consent",
    operation_id = "consent_text_upcoming",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Versi teks terjadwal berikutnya.", body = ConsentTextEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau bukan realm pasien, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Tidak ada versi teks terjadwal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn upcoming_consent_text(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    _principal: Principal,
) -> Response {
    let r = svc::upcoming(state.pool(), state.clock(), state.consent_draft_policy())
        .await
        .and_then(|t| {
            ConsentTextDto::from_text(t)
                .map_err(|_| RequestError::Internal("upcoming_consent_text_timestamp_format"))
        });
    match r {
        Ok(d) => ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response(),
        Err(e) => fail(&state, cid, e),
    }
}
