//! Handler perusahaan dibuatkan Verifikator (`POST /backoffice/v1/corporate-clients`, F1-T105; US-1903) dan slot unggah
//! dokumennya (`POST /backoffice/v1/corporate-client-document-upload-slots`, US-1903 AC1, TD-633).
//! Kebijakan: sub-peran Verifikator (`policy.rs`); token, status akun, sesi, dan sub-peran ditegakkan
//! middleware crate `authz` sebelum handler (sub-peran lain `403`, realm lain termasuk HR realm `korporat`
//! `401`). Handler hanya mengurai DTO, memanggil satu fungsi `api`, dan memetakan hasil ke envelope ADR-034;
//! teks galat pustaka (serde, sqlx) tidak pernah diteruskan karena isian memuat NPWP (Terbatas) dan email.

use super::admin_create;
use super::api::{
    self as corporate, CorporateError, CorporateVerification, CreatedCorporateClientView,
    NewCorporateClientInput,
};
use super::documents_http::{
    CorporateUploadSlotDto, CorporateUploadSlotEnvelope, DocumentSlotRequest,
};
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::Json;
use axum::extract::rejection::JsonRejection;
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Sensitive};
use serde::{Deserialize, Serialize};
use std::fmt;
use utoipa::ToSchema;
use utoipa_axum::routes;

/// Pola rute untuk security log dan audit.
const CREATE_ROUTE: &str = "/backoffice/v1/corporate-clients";

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::verifier(), routes!(create_corporate_client))
        .routes(policy::verifier(), routes!(create_document_slot))
}

/// Perusahaan baru dari Verifikator (US-1903 AC1).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateClientCreateRequest {
    /// Nama badan usaha (maks 200 karakter).
    #[schema(
        example = "PT Contoh Sintetis",
        min_length = 1,
        max_length = 200,
        pattern = "^[^\\s\\x00-\\x1f\\x7f-\\x9f\\u200b-\\u200f\\u202a-\\u202e\\u2066-\\u2069\\ufeff][^\\x00-\\x1f\\x7f-\\x9f\\u200b-\\u200f\\u202a-\\u202e\\u2066-\\u2069\\ufeff]*$"
    )]
    legal_name: String,
    /// NIB: tepat 13 angka (KEPUTUSAN-325, sama dengan pendaftaran mandiri).
    #[schema(example = "1234567890123", pattern = "^[0-9]{13}$")]
    nib: String,
    /// NPWP badan (Terbatas): tepat 16 angka.
    #[schema(example = "0123456789012345", pattern = "^[0-9]{16}$")]
    npwp: String,
    /// Alamat kantor (maks 500 karakter).
    #[schema(
        example = "Jl. Contoh No. 1, Jakarta",
        min_length = 1,
        max_length = 500,
        pattern = "^[^\\s\\x00-\\x1f\\x7f-\\x9f\\u200b-\\u200f\\u202a-\\u202e\\u2066-\\u2069\\ufeff][^\\x00-\\x1f\\x7f-\\x9f\\u200b-\\u200f\\u202a-\\u202e\\u2066-\\u2069\\ufeff]*$"
    )]
    office_address: String,
    /// Telepon kantor (maks 32 karakter).
    #[schema(
        example = "021-0000000",
        min_length = 1,
        max_length = 32,
        pattern = "^[^\\s\\x00-\\x1f\\x7f-\\x9f\\u200b-\\u200f\\u202a-\\u202e\\u2066-\\u2069\\ufeff][^\\x00-\\x1f\\x7f-\\x9f\\u200b-\\u200f\\u202a-\\u202e\\u2066-\\u2069\\ufeff]*$"
    )]
    office_phone: String,
    /// Email HR pertama: penerima undangan aktivasi (password dan TOTP) di realm `korporat`.
    #[schema(
        example = "hr@perusahaan.example",
        min_length = 5,
        max_length = 254,
        pattern = "^[A-Za-z0-9!#$%&'*+/=?^_`{|}~.-]{1,64}@[A-Za-z0-9-]+(\\.[A-Za-z0-9-]+)+$"
    )]
    hr_email: String,
    /// Dokumen perusahaan yang diperiksa Verifikator (US-1903 AC1): ketiganya wajib, masing-masing slot berbeda.
    documents: CorporateClientCreateDocuments,
}

/// ID slot unggah per jenis dokumen, dari `POST /backoffice/v1/corporate-client-document-upload-slots` yang berkasnya
/// sudah diunggah. Isi berkas diperiksa saat perusahaan dibuat.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateClientCreateDocuments {
    /// Dokumen NIB.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2a")]
    nib: String,
    /// Dokumen NPWP.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    npwp: String,
    /// Bukti kewenangan HR pertama: surat kuasa atau surat penugasan dari direksi, bertanda tangan.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    authority_proof: String,
}

impl fmt::Debug for CorporateClientCreateRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CorporateClientCreateRequest")
            .finish_non_exhaustive()
    }
}

/// Hasil pembuatan perusahaan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateClientCreatedDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    corporate_client_id: String,
    /// Selalu `active`: perusahaan dibuat Verifikator langsung Aktif (US-1903 AC1).
    #[schema(example = "active")]
    status: &'static str,
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    corporate_member_id: String,
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d")]
    hr_account_id: String,
    /// Selalu `processing`: pengguna HR dibuat dan email aktivasi dikirim worker beberapa saat setelah respons
    /// (ADR-030 butir 7-8); tautan berlaku 24 jam dan sekali pakai.
    #[schema(example = "processing")]
    hr_invitation: &'static str,
}

impl From<CreatedCorporateClientView> for CorporateClientCreatedDto {
    fn from(v: CreatedCorporateClientView) -> Self {
        Self {
            corporate_client_id: v.corporate_client_id.hyphenated().to_string(),
            status: "active",
            corporate_member_id: v.corporate_member_id.hyphenated().to_string(),
            hr_account_id: v.hr_account_id.hyphenated().to_string(),
            hr_invitation: "processing",
        }
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons pembuatan perusahaan.
    CorporateClientCreatedEnvelope {
        data: CorporateClientCreatedDto,
        created
    }
);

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

fn fail(state: &AppState, cid: CorrelationId, e: CorporateError) -> Response {
    if let CorporateError::Internal(what) = &e {
        tracing::error!(error = *what, "corporate_admin_create_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

/// Membuat perusahaan Aktif beserta dokumen NIB, NPWP, dan bukti kewenangan, lalu mengundang HR pertama (US-1903
/// AC1-AC4). Perusahaan langsung Aktif tanpa antrean verifikasi; HR menerima tautan aktivasi berlaku 24 jam dan sekali
/// pakai.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-clients",
    tag = "corporate-verification",
    operation_id = "corporate_client_create_by_admin",
    security(("bearer" = [])),
    request_body(content = CorporateClientCreateRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Perusahaan Aktif dibuat; undangan HR diproses.", body = CorporateClientCreatedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3110: NIB sudah dipakai perusahaan Aktif (US-1903 AC4, diubah CR-035). 3111: email HR sudah dipakai akun lain di realm korporat.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Berkas dokumen melebihi batas ukuran, atau badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json, atau jenis berkas dokumen menurut isinya bukan JPG, PNG, atau PDF aman.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid, dokumen belum lengkap, atau berkas dokumen tidak ditemukan/kedaluwarsa (`documents.<jenis>`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn create_corporate_client(
    axum::extract::State(state): axum::extract::State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<CorporateClientCreateRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let input = NewCorporateClientInput {
        legal_name: req.legal_name,
        nib: req.nib,
        npwp: Sensitive::new(req.npwp),
        office_address: req.office_address,
        office_phone: req.office_phone,
        hr_email: Sensitive::new(req.hr_email),
        documents: vec![
            ("nib".to_owned(), req.documents.nib),
            ("npwp".to_owned(), req.documents.npwp),
            ("authority_proof".to_owned(), req.documents.authority_proof),
        ],
    };
    let deps = CorporateVerification {
        pool: state.pool(),
        clock: state.clock(),
        files: state.files(),
    };
    match corporate::create_corporate_client_by_admin(&deps, &principal, CREATE_ROUTE, &input).await
    {
        Ok(v) => {
            let mut r = ApiSuccess(
                Success::created(CorporateClientCreatedDto::from(v)).with_correlation_id(cid),
            )
            .into_response();
            r.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            r
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Slot unggah dokumen perusahaan untuk Verifikator (US-1903 AC1): JPG/PNG paling besar 5.242.880 byte atau PDF paling
/// besar 10.485.760 byte; isi diperiksa saat perusahaan dibuat.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-client-document-upload-slots",
    tag = "corporate-verification",
    operation_id = "corporate_client_document_upload_slot_by_admin",
    security(("bearer" = [])),
    request_body(content = DocumentSlotRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Slot unggah diterbitkan.", body = CorporateUploadSlotEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Ukuran yang dinyatakan melebihi batas, atau badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Jenis bukan image/jpeg, image/png, atau application/pdf, atau badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Terlalu banyak slot unggah dalam satu jam.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn create_document_slot(
    axum::extract::State(state): axum::extract::State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<DocumentSlotRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let (content_type, size_bytes) = req.into_parts();
    let deps = CorporateVerification {
        pool: state.pool(),
        clock: state.clock(),
        files: state.files(),
    };
    let ticket = admin_create::create_slot(&deps, &principal, content_type, size_bytes)
        .await
        .and_then(|t| {
            CorporateUploadSlotDto::from_ticket(t)
                .map_err(|_| CorporateError::Internal("upload_slot_dto"))
        });
    match ticket {
        Ok(d) => {
            let mut r = ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response();
            r.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            r
        }
        Err(e) => fail(&state, cid, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_constant_matches_registered_path_and_requires_verifier() {
        let router = router();
        let entries: Vec<_> = router.registry().iter().collect();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().any(|((_, p), _)| p == CREATE_ROUTE));
        assert!(
            entries
                .iter()
                .any(|((_, p), _)| p == admin_create::SLOT_ROUTE)
        );
        for ((method, _), p) in entries {
            assert_eq!(method, "POST");
            assert_eq!(p, &policy::verifier());
        }
    }
}
