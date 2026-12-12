//! Handler daftar persetujuan milik pasien (`GET /patient/v1/consents`, US-1601 AC1). Rute berkebijakan
//! (`policy.rs`); token, status akun, dan sesi ditegakkan middleware crate `authz` sebelum handler. Handler hanya
//! memanggil satu fungsi service dan memetakan hasil ke envelope ADR-034 (daftar tanpa paginasi: `data.items`).
//! Respons tidak boleh disimpan cache (data pribadi).

use super::error::RequestError;
use super::policy;
use super::records_service::{self as svc, ConsentChannel, ConsentRecordView, ConsentStatus};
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
    PolicyRouter::new().routes(policy::own_consents(), routes!(patient_consents))
}

/// Status terkini butir: disetujui atau ditarik.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ConsentStatusDto {
    /// Disetujui.
    Granted,
    /// Ditarik.
    Withdrawn,
}

/// Kanal tempat bukti terakhir dicatat.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ConsentChannelDto {
    /// Aplikasi pasien.
    PatientApp,
    /// Backoffice Ruang Sehat.
    Backoffice,
}

/// Satu butir persetujuan yang pernah diberikan atau ditarik pasien, dengan status terkininya (US-1601 AC1:
/// butir, versi, tanggal; US-104 AC2: versi teks, butir, waktu, kanal).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ConsentRecordDto {
    #[schema(example = "01a2008d-7400-7000-8000-000000000a4a")]
    consent_item_id: String,
    /// Penerima layanan yang dimaksud bukti ini (mis. persetujuan wali untuk anak); `null` untuk persetujuan pasien
    /// pemilik akun sendiri.
    #[schema(required, example = json!(null))]
    care_recipient_id: Option<String>,
    #[schema(example = "data_processing")]
    item_code: String,
    label: String,
    /// Butir utama (penarikannya membuat akun "Persetujuan ditarik", US-1601 AC2).
    is_primary: bool,
    /// Butir wajib pada versinya.
    is_required: bool,
    #[schema(example = "01a2008d-7400-7000-8000-000000000a49")]
    consent_text_version_id: String,
    /// Jenis teks: `patient_data_processing`, `family_adult_statement`, atau `guardian_consent`.
    #[schema(example = "patient_data_processing")]
    consent_type: String,
    #[schema(example = "0.1-draf")]
    version_label: String,
    /// Mulai berlakunya versi teks. Bandingkan `consent_text_version_id` dengan `GET /patient/v1/consent-texts/current`
    /// untuk mengetahui apakah versi yang berlaku sudah disetujui (US-104 AC4).
    #[schema(format = DateTime, example = "2026-11-22T00:00:01Z")]
    effective_from: String,
    status: ConsentStatusDto,
    channel: ConsentChannelDto,
    /// Waktu bukti terakhir (jam server).
    #[schema(format = DateTime, example = "2027-03-01T03:00:00Z")]
    recorded_at: String,
}

impl ConsentRecordDto {
    fn from_view(v: ConsentRecordView) -> Result<Self, time::error::Format> {
        Ok(Self {
            consent_item_id: v.consent_item_id.hyphenated().to_string(),
            care_recipient_id: v.care_recipient_id.map(|id| id.hyphenated().to_string()),
            item_code: v.item_code,
            label: v.label,
            is_primary: v.is_primary,
            is_required: v.is_required,
            consent_text_version_id: v.consent_text_version_id.hyphenated().to_string(),
            consent_type: v.consent_type,
            version_label: v.version_label,
            effective_from: v.effective_from.format(&Rfc3339)?,
            status: match v.status {
                ConsentStatus::Granted => ConsentStatusDto::Granted,
                ConsentStatus::Withdrawn => ConsentStatusDto::Withdrawn,
            },
            channel: match v.channel {
                ConsentChannel::PatientApp => ConsentChannelDto::PatientApp,
                ConsentChannel::Backoffice => ConsentChannelDto::Backoffice,
            },
            recorded_at: v.recorded_at.format(&Rfc3339)?,
        })
    }
}

envelope_schema!(
    /// Daftar persetujuan milik pasien (ADR-034 butir 3, tanpa paginasi); isi sebenarnya `envelope::Success`.
    ConsentRecordListEnvelope {
        items: ConsentRecordDto,
        ConsentRecordList
    }
);

fn fail(state: &AppState, cid: CorrelationId, e: RequestError) -> Response {
    // Hanya nama bagian: tanpa ID pasien atau butir di log.
    if let RequestError::Internal(what) = &e {
        tracing::error!(error = *what, "consent_list_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Persetujuan yang pernah diberikan atau ditarik pasien akun pemanggil, dengan status terkini per butir (US-1601
/// AC1, US-104 AC2): versi terbaru lebih dulu, lalu urutan tampilan butir. Subjek selalu akun pemanggil (tanpa ID di
/// path), sehingga persetujuan pasien lain tidak dapat dibaca (KU-03). Daftar kosong bila belum ada bukti.
#[utoipa::path(
    get,
    path = "/patient/v1/consents",
    tag = "consent",
    operation_id = "consent_list_own",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Persetujuan milik pemanggil.", body = ConsentRecordListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau bukan realm pasien, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun belum memiliki data pasien.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn patient_consents(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let items = match svc::own_consents(state.pool(), &principal).await {
        Ok(v) => v,
        Err(e) => return fail(&state, cid, e),
    };
    match items
        .into_iter()
        .map(ConsentRecordDto::from_view)
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(d) => no_store(ApiSuccess(Success::list(d).with_correlation_id(cid)).into_response()),
        Err(_) => fail(
            &state,
            cid,
            RequestError::Internal("consent_list_timestamp_format"),
        ),
    }
}
