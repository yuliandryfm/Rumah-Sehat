//! Handler penarikan persetujuan pasien (`POST /patient/v1/consents/withdrawals`, US-1601 AC2, AC4). Rute berkebijakan
//! pasien (`policy.rs`); token, status akun, dan sesi ditegakkan middleware crate `authz` sebelum handler. Handler hanya
//! mengurai DTO, memanggil satu fungsi service, dan memetakan hasil ke envelope ADR-034. Respons tidak boleh disimpan
//! cache (data pribadi).

use super::error::RequestError;
use super::policy;
use super::withdraw_service::{self as svc, WITHDRAW_ITEMS_MAX, WithdrawCtx, Withdrawn};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::profile::api::ProcessingStatus;
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(policy::consent_withdrawal(), routes!(withdraw_consents))
}

/// ID butir persetujuan (UUID bertanda hubung).
#[derive(Deserialize, ToSchema)]
#[serde(transparent)]
#[schema(
    example = "01a2008d-7400-7000-8000-000000000a4a",
    pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
)]
pub(super) struct WithdrawItemRef(String);

/// Penarikan butir persetujuan (US-1601 AC2, AC4). Kirim `consent_item_id` dari `GET /patient/v1/consents` setelah
/// pasien membaca akibatnya dan mengonfirmasi.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ConsentWithdrawalRequest {
    /// Butir yang ditarik (persetujuan pemrosesan data milik pasien sendiri). Butir lain dengan tujuan (`item_code`)
    /// yang sama ikut ditarik.
    #[schema(min_items = 1, max_items = 20)]
    consent_item_ids: Vec<WithdrawItemRef>,
    /// Harus `true`: pasien telah membaca akibat penarikan dan mengonfirmasi (US-1601 AC2).
    #[schema(example = true)]
    confirmed: bool,
}

/// Status pemrosesan data akun.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ProcessingStatusDto {
    /// Normal.
    Normal,
    /// "Persetujuan ditarik" (butir utama ditarik, US-1601 AC2).
    ConsentWithdrawn,
    /// "Pemrosesan dibatasi" oleh Petugas PDP (US-1603 AC6).
    Restricted,
}

impl From<ProcessingStatus> for ProcessingStatusDto {
    fn from(s: ProcessingStatus) -> Self {
        match s {
            ProcessingStatus::Normal => Self::Normal,
            ProcessingStatus::ConsentWithdrawn => Self::ConsentWithdrawn,
            ProcessingStatus::Restricted => Self::Restricted,
        }
    }
}

/// Hasil penarikan persetujuan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ConsentWithdrawalDto {
    /// Semua butir untuk tujuan yang diminta yang kini berstatus ditarik (termasuk yang sudah ditarik sebelumnya dan
    /// butir versi lain dengan `item_code` yang sama).
    #[schema(example = json!(["01a2008d-7400-7000-8000-000000000a4a"]))]
    withdrawn_consent_item_ids: Vec<String>,
    /// Jumlah bukti penarikan yang baru dicatat permintaan ini. `0` = semua sudah ditarik sebelumnya.
    #[schema(example = 1, minimum = 0)]
    newly_recorded_count: u32,
    /// Status pemrosesan data akun sesudah penarikan.
    processing_status: ProcessingStatusDto,
}

impl From<Withdrawn> for ConsentWithdrawalDto {
    fn from(w: Withdrawn) -> Self {
        Self {
            withdrawn_consent_item_ids: w.withdrawn_item_ids.iter().map(Uuid::to_string).collect(),
            newly_recorded_count: u32::try_from(w.recorded).unwrap_or(u32::MAX),
            processing_status: w.processing_status.into(),
        }
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons penarikan persetujuan (ADR-034 butir 1).
    ConsentWithdrawalEnvelope {
        data: ConsentWithdrawalDto
    }
);

fn fail(state: &AppState, cid: CorrelationId, e: RequestError) -> Response {
    if let RequestError::Internal(what) = &e {
        tracing::error!(error = *what, "consent_withdrawal_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn body_error(e: &JsonRejection) -> RequestError {
    match e {
        e if crate::http_support::json_body_too_large(e) => RequestError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => RequestError::UnsupportedMediaType,
        // Teks galat serde tidak diteruskan.
        JsonRejection::JsonDataError(_) => RequestError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => RequestError::BadRequest,
    }
}

fn parse(req: &ConsentWithdrawalRequest) -> Result<Vec<Uuid>, RequestError> {
    if req.consent_item_ids.len() > WITHDRAW_ITEMS_MAX {
        return Err(RequestError::Validation(vec![FieldError::new(
            "consent_item_ids",
            "invalid",
            "Pilih 1 sampai 20 butir persetujuan",
        )]));
    }
    req.consent_item_ids
        .iter()
        .map(|s| Uuid::parse_str(&s.0))
        .collect::<Result<Vec<Uuid>, _>>()
        .map_err(|_| {
            RequestError::Validation(vec![FieldError::new(
                "consent_item_ids",
                "invalid_format",
                "ID butir persetujuan tidak valid",
            )])
        })
}

/// Menarik butir persetujuan pemrosesan data milik pemanggil (US-1601 AC2, AC4) setelah pasien membaca akibatnya dan
/// mengonfirmasi. Butir utama (`is_primary`) membuat akun berstatus "Persetujuan ditarik" (`consent_withdrawn`):
/// pasien tetap dapat melihat riwayat dan status, mengajukan hak subjek data, dan memberi persetujuan kembali; butir
/// tambahan hanya menghentikan tujuan butir itu. Bukti per butir dan event audit E-13 ditulis bersama. Idempoten:
/// butir yang sudah ditarik tidak dicatat ulang (`newly_recorded_count` = 0).
#[utoipa::path(
    post,
    path = "/patient/v1/consents/withdrawals",
    tag = "consent",
    operation_id = "consent_withdraw",
    security(("bearer" = [])),
    request_body(content = ConsentWithdrawalRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Penarikan tercatat (atau sudah tercatat sebelumnya).", body = ConsentWithdrawalEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau dari realm lain, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun belum memiliki data pasien.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid, tanpa konfirmasi (`confirmation_required`), atau butir bukan persetujuan milik pemanggil (`not_withdrawable`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn withdraw_consents(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<ConsentWithdrawalRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let items = match parse(&req) {
        Ok(v) => v,
        Err(e) => return fail(&state, cid, e),
    };
    let ctx = WithdrawCtx {
        pool: state.pool(),
        clock: state.clock(),
    };
    match svc::withdraw(&ctx, &principal, items, req.confirmed).await {
        Ok(w) => no_store(
            ApiSuccess(Success::ok(ConsentWithdrawalDto::from(w)).with_correlation_id(cid))
                .into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}
