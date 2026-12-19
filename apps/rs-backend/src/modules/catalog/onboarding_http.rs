//! Handler Back Office pendaftaran dan verifikasi rekanan (US-205 AC1, AC2). Semua rute hanya Verifikator
//! (`policy::partner_onboarding`); sub-peran lain `403` (tercatat middleware), realm lain `401`. Respons `no-store`.

use super::dto::{DeleteRequest, RemovedDto, RemovedEnvelope};
use super::error::CatalogError;
use super::finance_dto::{
    PartnerDocumentSlotRequest, PartnerDocumentUrlDto, PartnerDocumentUrlEnvelope,
    PartnerUploadSlotDto, PartnerUploadSlotEnvelope,
};
use super::onboarding::{self, OnboardingDeps, decision_input, delete_reason, registration_input};
use super::onboarding_dto::{
    DtoError, LicenseDocumentReviewRequest, LicenseDocumentReviewedDto,
    LicenseDocumentReviewedEnvelope, PartnerOnboardingDetailDto, PartnerOnboardingDetailEnvelope,
    PartnerOnboardingListEnvelope, PartnerOnboardingSummaryDto, PartnerRegisteredDto,
    PartnerRegisteredEnvelope, PartnerRegistrationRequest, PartnerRegistrationUpdateRequest,
    PartnerVerificationDto, PartnerVerificationEnvelope, PartnerVerificationRequest,
};
use super::onboarding_edit::{self, edit_input};
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::ErrorEnvelope;
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, Path, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::Serialize;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::partner_onboarding(), routes!(list_onboarding))
        .routes(policy::partner_onboarding(), routes!(register_partner))
        .routes(
            policy::partner_onboarding(),
            routes!(onboarding_detail, update_registration),
        )
        .routes(policy::partner_onboarding(), routes!(delete_registration))
        .routes(policy::partner_onboarding(), routes!(license_document_slot))
        .routes(
            policy::partner_onboarding(),
            routes!(license_document_download),
        )
        .routes(
            policy::partner_onboarding(),
            routes!(review_license_document),
        )
        .routes(policy::partner_onboarding(), routes!(decide_verification))
}

fn deps(state: &AppState) -> OnboardingDeps<'_> {
    OnboardingDeps {
        pool: state.pool(),
        clock: state.shared_clock(),
        files: state.files(),
    }
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: CatalogError) -> Response {
    if let CatalogError::Internal(what) = &e {
        tracing::error!(error = *what, "partner_onboarding_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn ok<T: Serialize>(cid: CorrelationId, d: T) -> Response {
    no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response())
}

fn created<T: Serialize>(cid: CorrelationId, d: T) -> Response {
    no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response())
}

fn list<T: Serialize>(cid: CorrelationId, d: Vec<T>) -> Response {
    no_store(ApiSuccess(Success::list(d).with_correlation_id(cid)).into_response())
}

/// Galat pembacaan badan JSON. Teks galat serde tidak diteruskan (dapat memuat nilai masukan).
fn body_error(e: &JsonRejection) -> CatalogError {
    match e {
        e if crate::http_support::json_body_too_large(e) => CatalogError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => CatalogError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => CatalogError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => CatalogError::BadRequest,
    }
}

/// ID di path yang bukan UUID = objek tidak ada (404).
fn path_id(raw: &str) -> Result<Uuid, CatalogError> {
    Uuid::parse_str(raw).map_err(|_| CatalogError::NotFound)
}

fn dto_error(_: DtoError) -> CatalogError {
    CatalogError::Internal("partner_onboarding_dto")
}

fn slot_dto_error(_: time::error::Format) -> CatalogError {
    CatalogError::Internal("timestamp_format")
}

const AUTH_401: &str = "Belum login, token tidak sah, atau akun nonaktif.";
const ROLE_403: &str = "Bukan Verifikator.";

/// Daftar rekanan untuk Verifikator (terbaru dulu) dengan status dan tiga syarat tampil (US-205 AC1, AC2 ditampilkan).
#[utoipa::path(
    get,
    path = "/backoffice/v1/partner-onboarding",
    tag = "partner-onboarding",
    operation_id = "partner_onboarding_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Daftar rekanan.", body = PartnerOnboardingListEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_onboarding(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = async {
        onboarding::list(state.pool(), &principal)
            .await?
            .into_iter()
            .map(|r| PartnerOnboardingSummaryDto::from_row(r).map_err(dto_error))
            .collect::<Result<Vec<_>, _>>()
    }
    .await;
    match r {
        Ok(d) => list(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mendaftarkan rekanan beserta dokumen izin usaha (US-205 AC1): status Menunggu verifikasi, integrasi Belum dimulai.
/// Berkas diperiksa isinya (jenis dari isi, PDF berkonten aktif ditolak). Dicatat E-10.
#[utoipa::path(
    post,
    path = "/backoffice/v1/partner-onboarding",
    tag = "partner-onboarding",
    operation_id = "partner_onboarding_register",
    security(("bearer" = [])),
    request_body(content = PartnerRegistrationRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Rekanan terdaftar, menunggu verifikasi.", body = PartnerRegisteredEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Slot unggah tidak ditemukan, sudah dipakai, atau kedaluwarsa.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan atau berkas terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json, atau jenis isi berkas tidak didukung.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (galat per isian).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn register_partner(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<PartnerRegistrationRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let input = registration_input(req.raw())?;
        let r = onboarding::register(&deps(&state), &principal, input).await?;
        PartnerRegisteredDto::new(&r).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => created(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Detail pendaftaran satu rekanan: data, kemampuan, dokumen izin, ringkasan rekening settlement (4 digit terakhir),
/// dan tiga syarat tampil.
#[utoipa::path(
    get,
    path = "/backoffice/v1/partner-onboarding/{partner_id}",
    tag = "partner-onboarding",
    operation_id = "partner_onboarding_detail",
    security(("bearer" = [])),
    params(("partner_id" = String, Path, description = "ID rekanan (UUID).")),
    responses(
        (status = 200, description = "Detail pendaftaran.", body = PartnerOnboardingDetailEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn onboarding_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let partner_id = path_id(&raw)?;
        let v = onboarding::detail(state.pool(), &principal, partner_id).await?;
        PartnerOnboardingDetailDto::from_view(v).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Menghapus pendaftaran yang masih Menunggu verifikasi atau Ditolak (hapus lunak dengan alasan, ADR-003). Rekanan berstatus lain
/// dinonaktifkan lewat US-207. Dicatat E-16.
#[utoipa::path(
    post,
    path = "/backoffice/v1/partner-onboarding/{partner_id}/delete",
    tag = "partner-onboarding",
    operation_id = "partner_onboarding_delete",
    security(("bearer" = [])),
    params(("partner_id" = String, Path, description = "ID rekanan (UUID).")),
    request_body(content = DeleteRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Pendaftaran dihapus.", body = RemovedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: rekanan tidak Menunggu verifikasi atau Ditolak, atau pernah Aktif lalu dikembalikan ke verifikasi (KEPUTUSAN-1832).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn delete_registration(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<DeleteRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let partner_id = path_id(&raw)?;
        let reason = delete_reason(&req.delete_reason)?;
        onboarding::delete(state.pool(), state.clock(), &principal, partner_id, reason).await
    }
    .await;
    match r {
        Ok(()) => ok(cid, RemovedDto { removed: true }),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengubah data rekanan (TD-656, KEPUTUSAN-1823, KEPUTUSAN-1824). Menunggu verifikasi: nama, jenis, alamat, zona
/// waktu, dan sumber sistem, dengan aturan yang sama dengan pendaftaran; bila nama badan usaha atau jenis berubah,
/// dokumen izin yang sudah Disetujui kembali ke Menunggu pemeriksaan. Aktif: nama tampil, alamat, dan zona waktu; nama
/// badan usaha atau jenis (termasuk "sekaligus outlet") boleh diubah dengan `confirm_reverification = true`, lalu
/// rekanan kembali ke Menunggu verifikasi dan dokumen Disetujui diperiksa ulang (KEPUTUSAN-1832); sumber sistem yang
/// berbeda dari data tersimpan `422` `not_allowed`; jadwal yang sudah tersimpan tetap memakai zona waktu saat
/// dijadwalkan. Rekanan yang dikembalikan ke verifikasi: semua kecuali sumber sistem. Rekening tidak diubah. Membalas
/// detail terbaru. Dicatat E-10 (hanya field yang berubah; isian yang sama dengan data tersimpan tidak dicatat).
#[utoipa::path(
    put,
    path = "/backoffice/v1/partner-onboarding/{partner_id}",
    tag = "partner-onboarding",
    operation_id = "partner_onboarding_update",
    security(("bearer" = [])),
    params(("partner_id" = String, Path, description = "ID rekanan (UUID).")),
    request_body(content = PartnerRegistrationUpdateRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Data pendaftaran tersimpan; detail terbaru.", body = PartnerOnboardingDetailEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: rekanan Nonaktif atau Ditolak. 3504: data rekanan sudah diubah sejak dibuka.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (galat per isian), field terkunci diubah (`not_allowed`), atau nama badan/jenis rekanan Aktif diubah tanpa `confirm_reverification` (`required`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn update_registration(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<PartnerRegistrationUpdateRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let partner_id = path_id(&raw)?;
        let input = edit_input(&req.raw(), &req.data_version, req.confirm_reverification)?;
        // Dokumen yang kembali ke Menunggu pemeriksaan terlihat di detail yang dibalas.
        onboarding_edit::update(state.pool(), state.clock(), &principal, partner_id, input).await?;
        let v = onboarding::detail(state.pool(), &principal, partner_id).await?;
        PartnerOnboardingDetailDto::from_view(v).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Slot unggah dokumen izin usaha rekanan (JPG/PNG ≤ 5 MiB atau PDF ≤ 10 MiB; isi diperiksa saat pendaftaran disimpan).
#[utoipa::path(
    post,
    path = "/backoffice/v1/partner-license-document-upload-slots",
    tag = "partner-onboarding",
    operation_id = "partner_license_document_upload_slot",
    security(("bearer" = [])),
    request_body(content = PartnerDocumentSlotRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Slot unggah.", body = PartnerUploadSlotEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Ukuran yang dinyatakan melebihi batas.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Jenis berkas tidak didukung.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Terlalu banyak slot unggah dalam satu jam.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn license_document_slot(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<PartnerDocumentSlotRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let t = onboarding::create_document_slot(
            &deps(&state),
            &principal,
            req.content_type,
            req.size_bytes,
        )
        .await?;
        PartnerUploadSlotDto::from_ticket(t).map_err(slot_dto_error)
    }
    .await;
    match r {
        Ok(d) => created(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// URL unduh dokumen izin usaha rekanan (Verifikator). E-05 dicatat sebelum URL terbit.
#[utoipa::path(
    post,
    path = "/backoffice/v1/partner-license-documents/{license_document_id}/document-download-url",
    tag = "partner-onboarding",
    operation_id = "partner_license_document_download_url",
    security(("bearer" = [])),
    params(("license_document_id" = String, Path, description = "ID dokumen izin (UUID).")),
    responses(
        (status = 200, description = "URL unduh berumur pendek.", body = PartnerDocumentUrlEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Dokumen, rekanan, atau berkas tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn license_document_download(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let t = onboarding::document_download_url(&deps(&state), &principal, id).await?;
        PartnerDocumentUrlDto::from_ticket(t).map_err(slot_dto_error)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Memeriksa satu dokumen izin usaha (US-205 AC2): setujui, atau tolak dengan alasan. Hanya dokumen Menunggu milik
/// rekanan Menunggu verifikasi. Dokumen yang sudah melewati tanggal berakhir tidak dapat disetujui. Dicatat E-10.
#[utoipa::path(
    post,
    path = "/backoffice/v1/partner-license-documents/{license_document_id}/review",
    tag = "partner-onboarding",
    operation_id = "partner_license_document_review",
    security(("bearer" = [])),
    params(("license_document_id" = String, Path, description = "ID dokumen izin (UUID).")),
    request_body(content = LicenseDocumentReviewRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Dokumen diperiksa.", body = LicenseDocumentReviewedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Dokumen atau rekanan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: dokumen sudah diperiksa atau rekanan tidak lagi Menunggu verifikasi. 3504: data rekanan sudah diubah sejak dibuka.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan atau versi data tidak valid, atau dokumen kedaluwarsa disetujui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn review_license_document(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<LicenseDocumentReviewRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = path_id(&raw)?;
        let input = decision_input(
            req.decision,
            "rejection_reason",
            req.rejection_reason.as_deref(),
            &req.data_version,
        )?;
        let status =
            onboarding::review_document(state.pool(), state.clock(), &principal, id, input).await?;
        LicenseDocumentReviewedDto::new(id, status).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Keputusan verifikasi rekanan (US-205 AC2): setujui (semua dokumen izin sudah disetujui; rekanan Aktif) atau tolak
/// dengan alasan (rekanan Ditolak). Rekanan tampil untuk pasien setelah margin dan integrasi juga terpenuhi. E-10.
#[utoipa::path(
    post,
    path = "/backoffice/v1/partner-onboarding/{partner_id}/verification",
    tag = "partner-onboarding",
    operation_id = "partner_onboarding_verification",
    security(("bearer" = [])),
    params(("partner_id" = String, Path, description = "ID rekanan (UUID).")),
    request_body(content = PartnerVerificationRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Keputusan tersimpan.", body = PartnerVerificationEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = AUTH_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = ROLE_403, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: rekanan tidak lagi Menunggu verifikasi. 3504: data rekanan sudah diubah sejak dibuka.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan atau versi data tidak valid, atau belum semua dokumen izin disetujui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn decide_verification(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<PartnerVerificationRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let partner_id = path_id(&raw)?;
        let input = decision_input(
            req.decision,
            "reason",
            req.reason.as_deref(),
            &req.data_version,
        )?;
        let status = onboarding::decide_verification(
            state.pool(),
            state.clock(),
            &principal,
            partner_id,
            input,
        )
        .await?;
        PartnerVerificationDto::new(partner_id, status).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}
