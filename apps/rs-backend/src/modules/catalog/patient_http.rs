//! Handler pencarian klinik dan lab (`/patient/v1/partners`, realm `pasien`, US-401), jadwal tersedia satu layanan
//! (`/patient/v1/service-offers/{offer_id}/slots`, realm `pasien`, US-401/US-402), dan informasi biaya MCU dan lab
//! tanpa login (`/patient/v1/service-offers`, US-601, US-602) untuk aplikasi pasien. Penegakan token, status akun, dan
//! sesi oleh middleware `authz`; rute informasi biaya publik dengan batas laju konten publik per alamat IP. Handler
//! hanya mengurai query/path, memanggil satu fungsi use case, dan memetakan hasil ke envelope ADR-034.

use super::error::CatalogError;
use super::patient_catalog::{self, SearchInput};
use super::patient_dto::{
    OfferSearchParams, OfferSlotParams, PartnerSearchParams, PatientPartnerDto,
    PatientPartnerEnvelope, PatientPartnerPageEnvelope, PatientSlotDto, PatientSlotPageEnvelope,
    PriceOfferDto, PriceOfferEnvelope, PriceOfferPageEnvelope,
};
use super::patient_price::{self, OfferSearchInput};
use super::patient_slots::{self, SlotListInput};
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess, ClientAddr};
use crate::openapi::ErrorEnvelope;
use crate::rate_limit::Verdict;
use authz::PolicyRouter;
use axum::Extension;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use observability::security;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::patient_catalog(), routes!(search_partners))
        .routes(policy::patient_catalog(), routes!(partner_detail))
        .routes(policy::patient_catalog(), routes!(offer_slots))
        .routes(policy::patient_price_info(), routes!(search_offers))
        .routes(policy::patient_price_info(), routes!(offer_detail))
}

const OFFERS_ROUTE: &str = "/patient/v1/service-offers";
const OFFER_ROUTE: &str = "/patient/v1/service-offers/{offer_id}";

/// Batas laju konten publik per alamat IP (ADR-027 butir 5), sebelum query/path dibaca.
fn public_limit(state: &AppState, addr: &ClientAddr, route: &str) -> Result<(), CatalogError> {
    match state.public_content_limit().check(addr.0) {
        Verdict::Allowed => Ok(()),
        Verdict::Limited { first } => {
            if first {
                security::rate_limited(None, route);
            }
            Err(CatalogError::RateLimited)
        }
    }
}

const READ_401: &str = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.";

fn fail(state: &AppState, cid: CorrelationId, e: CatalogError) -> Response {
    if let CatalogError::Internal(what) = &e {
        tracing::error!(error = *what, "catalog_request_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

fn query_error() -> CatalogError {
    CatalogError::Validation(vec![FieldError::new(
        "$query",
        "invalid_format",
        "Parameter tidak valid",
    )])
}

/// Cari klinik dan lab rekanan yang aktif dan terintegrasi beserta layanannya, berdasarkan jenis, kota, dan nama
/// layanan (US-401 AC1, AC3). Lokasi perangkat tidak diperlukan. Setiap layanan membawa harga bayar satu orang yang
/// sama dengan informasi biaya (`patient_price_idr`, `null` = sementara tidak tersedia, KU-08); jadwal belum termasuk.
#[utoipa::path(
    get,
    path = "/patient/v1/partners",
    tag = "partner-catalog",
    operation_id = "patient_partner_search",
    security(("bearer" = [])),
    params(PartnerSearchParams),
    responses(
        (status = 200, description = "Satu halaman klinik dan lab, urut nama.", body = PatientPartnerPageEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (jenis, teks pencarian, cursor, atau jumlah item).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn search_partners(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    params: Result<Query<PartnerSearchParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(p) = params.map_err(|_| query_error())?;
        patient_catalog::search_partners(
            state.pool(),
            &SearchInput {
                partner_type: p.partner_type.map(Into::into),
                city: p.city.as_deref(),
                service: p.q.as_deref(),
                cursor: p.cursor.as_deref(),
                limit: p.limit,
            },
        )
        .await
    }
    .await;
    match r {
        Ok((items, meta)) => {
            let items: Vec<PatientPartnerDto> = items.into_iter().map(Into::into).collect();
            ApiSuccess(Success::page(items, meta).with_correlation_id(cid)).into_response()
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Detail satu klinik atau lab beserta semua layanannya (US-401 AC1). Rekanan yang tidak ada, nonaktif, atau belum
/// terintegrasi dijawab 404 yang sama.
#[utoipa::path(
    get,
    path = "/patient/v1/partners/{partner_id}",
    tag = "partner-catalog",
    operation_id = "patient_partner_get",
    security(("bearer" = [])),
    params(("partner_id" = String, Path, description = "ID rekanan (UUID).")),
    responses(
        (status = 200, description = "Detail klinik atau lab.", body = PatientPartnerEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan tidak ada, nonaktif, atau belum terintegrasi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn partner_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CatalogError::NotFound)?;
        patient_catalog::partner_detail(state.pool(), id).await
    }
    .await;
    match r {
        Ok(p) => ApiSuccess(Success::ok(PatientPartnerDto::from(p)).with_correlation_id(cid))
            .into_response(),
        Err(e) => fail(&state, cid, e),
    }
}

/// Cari dan bandingkan biaya pemeriksaan lab dan paket MCU antar-rekanan, termasuk untuk pengguna yang belum masuk
/// (US-601 AC1). Satu item = satu layanan di satu rekanan yang aktif dan terintegrasi; filter `service_type_id`
/// membandingkan satu layanan antar-rekanan; `sort=price_asc` mengurutkan harga terendah dahulu. `patient_price_idr`
/// `null` = harga sementara tidak tersedia (AC3, KU-08).
#[utoipa::path(
    get,
    path = "/patient/v1/service-offers",
    tag = "price-info",
    operation_id = "patient_service_offer_search",
    params(OfferSearchParams),
    responses(
        (status = 200, description = "Satu halaman layanan per rekanan, urut nama layanan lalu nama rekanan (bawaan) atau harga terendah dahulu dengan harga tidak tersedia di akhir.", body = PriceOfferPageEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (jenis, teks pencarian, ID jenis layanan, urutan, cursor, atau jumlah item).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas laju per alamat IP terlampaui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn search_offers(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    addr: ClientAddr,
    params: Result<Query<OfferSearchParams>, QueryRejection>,
) -> Response {
    let r = async {
        public_limit(&state, &addr, OFFERS_ROUTE)?;
        let Query(p) = params.map_err(|_| query_error())?;
        patient_price::search_offers(
            state.pool(),
            &OfferSearchInput {
                partner_type: p.partner_type.map(Into::into),
                city: p.city.as_deref(),
                service: p.q.as_deref(),
                service_type_id: p.service_type_id.as_deref(),
                sort: p.sort.map(Into::into).unwrap_or_default(),
                cursor: p.cursor.as_deref(),
                limit: p.limit,
            },
        )
        .await
    }
    .await;
    match r {
        Ok((items, meta)) => {
            let items: Vec<PriceOfferDto> = items.into_iter().map(Into::into).collect();
            ApiSuccess(Success::page(items, meta).with_correlation_id(cid)).into_response()
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Rincian satu layanan di satu rekanan (US-601 AC2), juga dibuka ulang oleh aplikasi setelah pengguna masuk atau
/// melengkapi verifikasi agar kembali ke layanan yang sama (US-602 AC2). Layanan yang tidak ada, terhapus, paket
/// korporat, atau rekanannya tidak tampil dijawab 404 yang sama.
#[utoipa::path(
    get,
    path = "/patient/v1/service-offers/{offer_id}",
    tag = "price-info",
    operation_id = "patient_service_offer_get",
    params(("offer_id" = String, Path, description = "ID pilihan layanan rekanan (UUID).")),
    responses(
        (status = 200, description = "Rincian layanan di satu rekanan.", body = PriceOfferEnvelope, content_type = "application/json"),
        (status = 404, description = "Layanan tidak ada, tidak lagi disediakan, atau rekanannya tidak tampil.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas laju per alamat IP terlampaui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn offer_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    addr: ClientAddr,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        public_limit(&state, &addr, OFFER_ROUTE)?;
        let id = Uuid::parse_str(&raw).map_err(|_| CatalogError::NotFound)?;
        patient_price::offer_detail(state.pool(), id).await
    }
    .await;
    match r {
        Ok(o) => {
            ApiSuccess(Success::ok(PriceOfferDto::from(o)).with_correlation_id(cid)).into_response()
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Jadwal tersedia satu layanan klinik/lab dari salinan jadwal rekanan (US-401 AC1 jadwal berlabel zona waktu rekanan,
/// AB-40; dipilih saat memesan US-402 AC1), urut waktu mulai. Hanya jadwal yang belum lewat dan kuota salinannya belum
/// habis; ketersediaan akhir diperiksa ke rekanan saat memesan (`3208`). Satu halaman bisa berisi kurang dari `limit`
/// (bahkan kosong) dengan `has_more` = `true` bila banyak jadwal sedang ditahan pesanan lain; lanjutkan dengan
/// `next_cursor`. Layanan yang tidak ada, tidak lagi disediakan, atau rekanannya tidak tampil dijawab 404 yang sama.
#[utoipa::path(
    get,
    path = "/patient/v1/service-offers/{offer_id}/slots",
    tag = "partner-catalog",
    operation_id = "patient_service_offer_slot_list",
    security(("bearer" = [])),
    params(
        ("offer_id" = String, Path, description = "ID pilihan layanan rekanan (UUID)."),
        OfferSlotParams
    ),
    responses(
        (status = 200, description = "Satu halaman jadwal tersedia, urut waktu mulai.", body = PatientSlotPageEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Layanan tidak ada, tidak lagi disediakan, atau rekanannya tidak tampil.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (cursor atau jumlah item).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn offer_slots(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    Path(raw): Path<String>,
    params: Result<Query<OfferSlotParams>, QueryRejection>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CatalogError::NotFound)?;
        let Query(p) = params.map_err(|_| query_error())?;
        let (items, meta) = patient_slots::offer_slots(
            state.pool(),
            id,
            &SlotListInput {
                cursor: p.cursor.as_deref(),
                limit: p.limit,
            },
        )
        .await?;
        let items = items
            .into_iter()
            .map(PatientSlotDto::try_from_slot)
            .collect::<Option<Vec<_>>>()
            .ok_or(CatalogError::Internal("slot_timestamp_format"))?;
        Ok::<_, CatalogError>((items, meta))
    }
    .await;
    match r {
        Ok((items, meta)) => {
            ApiSuccess(Success::page(items, meta).with_correlation_id(cid)).into_response()
        }
        Err(e) => fail(&state, cid, e),
    }
}
