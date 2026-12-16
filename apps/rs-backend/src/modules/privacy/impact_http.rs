//! Handler pesanan terdampak penarikan persetujuan (`GET /patient/v1/consents/withdrawal-impact`, US-1601 AC3). Rute
//! berkebijakan pasien (`policy.rs`); token, status akun, dan sesi ditegakkan middleware crate `authz` sebelum handler.
//! Handler hanya memanggil satu fungsi service dan memetakan hasil ke envelope ADR-034. Respons tidak boleh disimpan
//! cache (data pribadi).

use super::error::RequestError;
use super::impact_service as svc;
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::ordering::api::ScheduledPaidOrder;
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
    PolicyRouter::new().routes(policy::withdrawal_impact(), routes!(withdrawal_impact))
}

/// Jenis pesanan terjadwal.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ScheduledOrderKindDto {
    /// Pendaftaran klinik.
    ClinicRegistration,
    /// Pendaftaran lab.
    LabRegistration,
}

/// Akibat penarikan butir utama atas pesanan.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum WithdrawalEffectDto {
    /// Pesanan terjadwal dibatalkan dengan aturan pembatalan pasien (RF-01 atau RF-02, US-1601 AC3).
    CancelledWithPatientCancellationRules,
}

/// Satu pesanan terjadwal terbayar yang belum dimulai.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AffectedOrderDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d")]
    order_id: String,
    /// Nomor pesanan yang dibaca manusia (`RS-YYMMDD-XXXXXX`).
    #[schema(example = "RS-270301-2HQ8WN")]
    order_number: String,
    kind: ScheduledOrderKindDto,
    /// Penerima layanan; `null` bila sudah dihapus dari akun.
    #[schema(required)]
    care_recipient_id: Option<String>,
    /// Nama layanan saat dipesan.
    service_name: String,
    /// Mulai jadwal.
    #[schema(format = DateTime, example = "2027-03-02T02:00:00Z")]
    scheduled_start_at: String,
    /// Akhir jadwal.
    #[schema(format = DateTime, example = "2027-03-02T02:30:00Z")]
    scheduled_end_at: String,
    /// Zona waktu rekanan (IANA).
    #[schema(example = "Asia/Jakarta")]
    time_zone: String,
    effect: WithdrawalEffectDto,
}

impl AffectedOrderDto {
    fn from_order(o: ScheduledPaidOrder) -> Result<Self, RequestError> {
        let kind = match o.order_kind {
            "clinic_registration" => ScheduledOrderKindDto::ClinicRegistration,
            "lab_registration" => ScheduledOrderKindDto::LabRegistration,
            _ => return Err(RequestError::Internal("order_kind")),
        };
        let ts = |t: time::OffsetDateTime| {
            t.format(&Rfc3339)
                .map_err(|_| RequestError::Internal("withdrawal_impact_timestamp_format"))
        };
        Ok(Self {
            order_id: o.order_id.hyphenated().to_string(),
            order_number: o.order_number,
            kind,
            care_recipient_id: o.care_recipient_id.map(|id| id.hyphenated().to_string()),
            service_name: o.service_name,
            scheduled_start_at: ts(o.scheduled_start_at)?,
            scheduled_end_at: ts(o.scheduled_end_at)?,
            time_zone: o.time_zone,
            effect: WithdrawalEffectDto::CancelledWithPatientCancellationRules,
        })
    }
}

/// Pesanan yang terdampak bila butir persetujuan utama ditarik (US-1601 AC3).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct WithdrawalImpactDto {
    /// Pesanan terjadwal terbayar yang belum dimulai, jadwal terdekat dulu. Kosong = tidak ada pesanan terdampak.
    affected_orders: Vec<AffectedOrderDto>,
}

envelope_schema!(
    /// Bentuk dokumentasi respons pesanan terdampak penarikan persetujuan (ADR-034 butir 1).
    WithdrawalImpactEnvelope {
        data: WithdrawalImpactDto
    }
);

fn fail(state: &AppState, cid: CorrelationId, e: RequestError) -> Response {
    // Hanya nama bagian: tanpa ID pasien atau pesanan di log.
    if let RequestError::Internal(what) = &e {
        tracing::error!(error = *what, "withdrawal_impact_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Pesanan milik pemanggil yang terdampak bila butir persetujuan utama ditarik (US-1601 AC3). Ditampilkan sebelum
/// pasien mengonfirmasi penarikan (`POST /patient/v1/consents/withdrawals`): pesanan terjadwal terbayar yang belum
/// dimulai akan dibatalkan dengan aturan pembatalan pasien; pesanan produk yang sudah dibayar tetap diselesaikan sampai
/// diterima. Penarikan butir tambahan tidak memengaruhi pesanan (US-1601 AC4). Subjek selalu akun pemanggil.
#[utoipa::path(
    get,
    path = "/patient/v1/consents/withdrawal-impact",
    tag = "consent",
    operation_id = "consent_withdrawal_impact",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Pesanan terdampak milik pemanggil (bisa kosong).", body = WithdrawalImpactEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau bukan realm pasien, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun belum memiliki data pasien.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn withdrawal_impact(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = svc::own_impact(state.pool(), &principal)
        .await
        .and_then(|orders| {
            orders
                .into_iter()
                .map(AffectedOrderDto::from_order)
                .collect::<Result<Vec<_>, _>>()
        });
    match r {
        Ok(affected_orders) => no_store(
            ApiSuccess(
                Success::ok(WithdrawalImpactDto { affected_orders }).with_correlation_id(cid),
            )
            .into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}
