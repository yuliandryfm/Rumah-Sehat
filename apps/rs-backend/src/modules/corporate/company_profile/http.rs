//! Handler Profil perusahaan (CR-054 paket 1): `GET /v1/corporate/company-profile`, kebijakan
//! `policy::hr_company_profile` (HR perusahaan Aktif, Menunggu verifikasi, atau Ditolak; Nonaktif `401` `2004`, token
//! realm lain `401`, oleh middleware). Tanpa parameter path, query, atau isi: perusahaan selalu dari keanggotaan sesi
//! (ADR-028 butir 1); query apa pun diabaikan karena tidak diekstrak. Terdaftar di harness isolasi
//! `tests/corporate_isolation.rs` (H-18). Respons `no-store`.
//!
//! CR-054 paket 2: `PATCH /v1/corporate/company-profile/contact` (Super Admin HR, `policy::hr_company_contact`) mengubah
//! alamat/telepon kantor (`contact.rs`).

use super::contact;
use super::dto::{
    CorporateCompanyContactDto, CorporateCompanyContactEnvelope, CorporateCompanyContactRequest,
    CorporateCompanyProfileDto, CorporateCompanyProfileEnvelope,
};
use super::service;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::ErrorEnvelope;
use authz::{CorporateScope, PolicyRouter};
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::CorrelationId;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::hr_company_profile(), routes!(company_profile))
        .routes(policy::hr_company_contact(), routes!(change_contact))
}

fn body_error(e: &JsonRejection) -> CorporateError {
    match e {
        e if crate::http_support::json_body_too_large(e) => CorporateError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => CorporateError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => CorporateError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => CorporateError::BadRequest,
    }
}

/// Mengubah alamat dan/atau telepon kantor perusahaan Anda (Super Admin HR, perusahaan Aktif). Langsung berlaku tanpa
/// pemeriksaan Verifikator; field yang tidak dikirim tidak diubah. Nama badan usaha, NIB, dan NPWP tidak dapat diubah di
/// sini. Invoice yang sudah terbit tidak berubah.
#[utoipa::path(
    patch,
    path = "/v1/corporate/company-profile/contact",
    tag = "corporate-company-profile",
    operation_id = "corporate_company_contact_change",
    security(("bearer" = [])),
    request_body(content = CorporateCompanyContactRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Kontak kantor setelah perubahan.", body = CorporateCompanyContactEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif, atau pemanggil bukan Super Admin HR (`2003`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Perusahaan tidak ditemukan (dihapus saat permintaan berjalan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid, kosong, atau sama dengan data tersimpan (`no_change`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn change_contact(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    body: Result<Json<CorporateCompanyContactRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let Json(req) = body.map_err(|e| body_error(&e))?;
        let input = contact::validate(req.office_address.as_deref(), req.office_phone.as_deref())?;
        let v = contact::change_contact(state.pool(), state.clock(), &scope, input).await?;
        Ok::<_, CorporateError>(CorporateCompanyContactDto::from_view(v))
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => {
            if let CorporateError::Internal(what) = &e {
                tracing::error!(error = *what, "corporate_company_contact_request_failed");
            }
            no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
        }
    }
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Profil perusahaan Anda (hanya baca): nama badan usaha, NIB, NPWP tersamar, alamat dan telepon kantor, status, asal
/// pendaftaran, waktu pengajuan terakhir, sejak kapan Aktif, dokumen verifikasi (jenis dan waktu unggah, tanpa berkas),
/// dan jumlah HR aktif. Juga untuk perusahaan yang menunggu verifikasi atau ditolak.
#[utoipa::path(
    get,
    path = "/v1/corporate/company-profile",
    tag = "corporate-company-profile",
    operation_id = "corporate_company_profile",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Profil perusahaan pemanggil.", body = CorporateCompanyProfileEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Perusahaan tidak ditemukan (dihapus saat permintaan berjalan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn company_profile(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
) -> Response {
    let r = async {
        let v = service::profile(state.pool(), &scope).await?;
        CorporateCompanyProfileDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => {
            if let CorporateError::Internal(what) = &e {
                tracing::error!(error = *what, "corporate_company_profile_request_failed");
            }
            no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
        }
    }
}
