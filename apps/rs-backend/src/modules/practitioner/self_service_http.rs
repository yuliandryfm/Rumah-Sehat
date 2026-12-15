//! Handler layanan mandiri tenaga kesehatan yang sudah login (`/practitioner/v1`, `openapi/nakes.json`, US-202 B2).
//! Setiap rute berkebijakan `Policy::health_worker()`: token realm `nakes` dengan bukti faktor kedua (`amr`), akun
//! `health_worker` aktif, dan sesi yang tidak dicabut ditegakkan middleware `authz` sebelum handler. Tidak ada ID
//! tenaga kesehatan atau dokumen di permintaan: profil selalu dari akun pemanggil, dan isian yang tidak dikenal ditolak
//! `deny_unknown_fields` (422).
//!
//! Alur unggah tiga langkah (ADR-018): `POST /practitioner/v1/license-document-upload-slots` → unggah langsung ke
//! object storage → `POST /practitioner/v1/license-documents`. URL dan field unggah adalah rahasia berumur pendek:
//! tidak pernah dicatat (`Debug` manual menyamarkannya, KEPUTUSAN-122).

use super::self_service::{self as use_case, Deps, LicenseDocumentView, VerificationView};
use super::self_service_error::SelfServiceError;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::platform::api::{UploadInstruction, UploadTicket};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{Policy, PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::{Deserialize, Serialize};
use std::fmt;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use utoipa_axum::routes;

/// Pola rute untuk security log dan audit.
const SLOT_ROUTE: &str = "/practitioner/v1/license-document-upload-slots";
const CONFIRM_ROUTE: &str = "/practitioner/v1/license-documents";

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(Policy::health_worker(), routes!(verification_status))
        .routes(Policy::health_worker(), routes!(create_slot))
        .routes(Policy::health_worker(), routes!(confirm_document))
}

fn deps(state: &AppState) -> Deps<'_> {
    Deps {
        pool: state.pool(),
        clock: state.clock(),
        files: state.files(),
    }
}

fn fail(state: &AppState, cid: CorrelationId, e: SelfServiceError) -> Response {
    if let SelfServiceError::Internal(what) = &e {
        tracing::error!(error = *what, "practitioner_self_service_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

/// Respons berisi status pribadi atau URL unggah tidak disimpan cache mana pun.
fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn body_error(e: &JsonRejection) -> SelfServiceError {
    match e {
        e if crate::http_support::json_body_too_large(e) => SelfServiceError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => SelfServiceError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => SelfServiceError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => SelfServiceError::BadRequest,
    }
}

/// Nilai tersimpan tidak dapat dibentuk menjadi DTO (data rusak); dipetakan ke 500.
struct DtoError;

fn dto_error(_: DtoError) -> SelfServiceError {
    SelfServiceError::Internal("practitioner_self_service_dto")
}

fn ts(t: OffsetDateTime) -> Result<String, DtoError> {
    t.format(&Rfc3339).map_err(|_| DtoError)
}

/// Status verifikasi tenaga kesehatan (DD A4.1 `verification_status`).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
enum VerificationStatusDto {
    /// Menunggu verifikasi.
    Pending,
    /// Terverifikasi.
    Approved,
    /// Ditolak Verifikator (tenaga kesehatan dapat memperbaiki dokumen).
    Rejected,
}

impl VerificationStatusDto {
    fn parse(code: &str) -> Result<Self, DtoError> {
        match code {
            "pending" => Ok(Self::Pending),
            "approved" => Ok(Self::Approved),
            "rejected" => Ok(Self::Rejected),
            _ => Err(DtoError),
        }
    }
}

/// Status pemeriksaan satu dokumen (DD A4.2 `review_status`; baris yang digantikan tidak pernah tampil).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
enum ReviewStatusDto {
    /// Menunggu pemeriksaan Verifikator (termasuk berkas yang belum diunggah).
    Pending,
    /// Disetujui Verifikator.
    Approved,
    /// Ditolak Verifikator; unggah berkas baru untuk memperbaiki.
    Rejected,
}

impl ReviewStatusDto {
    fn parse(code: &str) -> Result<Self, DtoError> {
        match code {
            "pending" => Ok(Self::Pending),
            "approved" => Ok(Self::Approved),
            "rejected" => Ok(Self::Rejected),
            _ => Err(DtoError),
        }
    }
}

/// Jenis tenaga kesehatan (US-202 AC1).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
enum ProfessionDto {
    /// Dokter.
    Doctor,
    /// Psikolog.
    Psychologist,
    /// Fisioterapis.
    Physiotherapist,
    /// Tenaga medis.
    MedicalStaff,
}

impl ProfessionDto {
    fn parse(code: &str) -> Result<Self, DtoError> {
        match code {
            "doctor" => Ok(Self::Doctor),
            "psychologist" => Ok(Self::Psychologist),
            "physiotherapist" => Ok(Self::Physiotherapist),
            "medical_staff" => Ok(Self::MedicalStaff),
            _ => Err(DtoError),
        }
    }
}

/// Jenis dokumen izin wajib (PB-14: STR dan SIP; daftar final menunggu L-07).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
enum LicenseDocumentTypeDto {
    /// Surat Tanda Registrasi.
    Str,
    /// Surat Izin Praktik.
    Sip,
}

impl LicenseDocumentTypeDto {
    fn as_str(self) -> &'static str {
        match self {
            Self::Str => "str",
            Self::Sip => "sip",
        }
    }

    fn parse(code: &str) -> Result<Self, DtoError> {
        match code {
            "str" => Ok(Self::Str),
            "sip" => Ok(Self::Sip),
            _ => Err(DtoError),
        }
    }
}

/// Status satu dokumen wajib. Nomor hanya empat karakter terakhir.
#[derive(Serialize, ToSchema)]
struct LicenseDocumentDto {
    document_type: LicenseDocumentTypeDto,
    /// Empat karakter terakhir nomor dokumen; `null` bila nomor kosong atau terlalu pendek untuk disamarkan.
    #[schema(example = "6789", required)]
    number_last4: Option<String>,
    /// Tanggal berakhir (SIP), `YYYY-MM-DD`; `null` untuk STR.
    #[schema(format = Date, example = "2029-12-31", required)]
    expires_on: Option<String>,
    /// Berkas dokumen sudah diunggah dan lolos validasi isi.
    file_uploaded: bool,
    review_status: ReviewStatusDto,
    /// Alasan penolakan dari Verifikator (hanya bila `review_status` = `rejected`).
    #[schema(required)]
    rejection_reason: Option<String>,
}

impl fmt::Debug for LicenseDocumentDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LicenseDocumentDto")
            .field("document_type", &self.document_type)
            .field("file_uploaded", &self.file_uploaded)
            .field("review_status", &self.review_status)
            .finish_non_exhaustive()
    }
}

impl LicenseDocumentDto {
    fn from_view(v: LicenseDocumentView) -> Result<Self, DtoError> {
        let date = time::macros::format_description!("[year]-[month]-[day]");
        Ok(Self {
            document_type: LicenseDocumentTypeDto::parse(v.document_type)?,
            number_last4: v.number_last4,
            expires_on: v
                .expires_on
                .map(|d| d.format(&date).map_err(|_| DtoError))
                .transpose()?,
            file_uploaded: v.file_uploaded,
            review_status: ReviewStatusDto::parse(&v.review_status)?,
            rejection_reason: v.rejection_reason,
        })
    }
}

/// Status pendaftaran dan verifikasi tenaga kesehatan pemanggil (US-202 AC2).
#[derive(Debug, Serialize, ToSchema)]
struct VerificationDto {
    verification_status: VerificationStatusDto,
    profession: ProfessionDto,
    /// Klinik penaung (ID dari `GET /practitioner/v1/clinics`).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    clinic_id: String,
    /// Dokumen wajib, urut `str`, `sip`.
    documents: Vec<LicenseDocumentDto>,
    /// Semua dokumen wajib sudah berberkas.
    documents_complete: bool,
}

impl VerificationDto {
    fn from_view(v: VerificationView) -> Result<Self, DtoError> {
        Ok(Self {
            verification_status: VerificationStatusDto::parse(&v.verification_status)?,
            profession: ProfessionDto::parse(&v.profession)?,
            clinic_id: v.clinic_id.hyphenated().to_string(),
            documents: v
                .documents
                .into_iter()
                .map(LicenseDocumentDto::from_view)
                .collect::<Result<_, _>>()?,
            documents_complete: v.documents_complete,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons status verifikasi.
    VerificationEnvelope {
        data: VerificationDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons dokumen tercatat.
    VerificationCreatedEnvelope {
        data: VerificationDto,
        created
    }
);

/// Permintaan slot unggah dokumen izin.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct LicenseSlotRequest {
    /// Jenis yang dinyatakan: `image/jpeg`, `image/png`, atau `application/pdf` (isi tetap diperiksa saat konfirmasi).
    #[schema(example = "image/jpeg")]
    content_type: String,
    /// Ukuran berkas (byte): maksimal 5.242.880 untuk foto dan 10.485.760 untuk PDF (NFR-SEC-08).
    #[schema(example = 204800, minimum = 1, maximum = 10485760)]
    size_bytes: u64,
}

/// Pasangan nama-nilai (field formulir POST atau header PUT); bagian dari tanda tangan URL unggah: tanpa `Debug`.
#[derive(Serialize, ToSchema)]
struct PractitionerNameValueDto {
    name: String,
    value: String,
}

/// Cara unggah langsung ke object storage.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
enum PractitionerUploadMethodDto {
    /// `multipart/form-data` POST ke `url` dengan semua `fields`, berkas sebagai field `file` terakhir.
    Post,
    /// `PUT` ke `url` dengan `headers` persis.
    Put,
}

/// Slot unggah yang diterbitkan. `url`, `fields`, dan `headers` rahasia berumur pendek.
#[derive(Serialize, ToSchema)]
struct PractitionerUploadSlotDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    upload_slot_id: String,
    #[schema(format = DateTime)]
    expires_at: String,
    method: PractitionerUploadMethodDto,
    url: String,
    /// Field formulir (POST); kosong untuk PUT.
    fields: Vec<PractitionerNameValueDto>,
    /// Header wajib (PUT); kosong untuk POST.
    headers: Vec<PractitionerNameValueDto>,
}

impl fmt::Debug for PractitionerUploadSlotDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PractitionerUploadSlotDto")
            .field("upload_slot_id", &self.upload_slot_id)
            .field("expires_at", &self.expires_at)
            .field("method", &self.method)
            .field("url", &"[REDACTED]")
            .field("fields", &"[REDACTED]")
            .field("headers", &"[REDACTED]")
            .finish()
    }
}

fn pairs(v: Vec<(String, String)>) -> Vec<PractitionerNameValueDto> {
    v.into_iter()
        .map(|(name, value)| PractitionerNameValueDto { name, value })
        .collect()
}

impl PractitionerUploadSlotDto {
    fn from_ticket(t: UploadTicket) -> Result<Self, DtoError> {
        let (method, url, fields, headers) = match t.instruction {
            UploadInstruction::Post { url, fields } => (
                PractitionerUploadMethodDto::Post,
                url,
                pairs(fields),
                Vec::new(),
            ),
            UploadInstruction::Put { url, headers } => (
                PractitionerUploadMethodDto::Put,
                url,
                Vec::new(),
                pairs(headers),
            ),
        };
        Ok(Self {
            upload_slot_id: t.upload_slot_id.hyphenated().to_string(),
            expires_at: ts(t.expires_at)?,
            method,
            url,
            fields,
            headers,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons slot unggah.
    PractitionerUploadSlotEnvelope {
        data: PractitionerUploadSlotDto,
        created
    }
);

/// Konfirmasi unggahan dokumen izin.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct LicenseConfirmRequest {
    document_type: LicenseDocumentTypeDto,
    /// ID slot dari `POST /practitioner/v1/license-document-upload-slots` yang berkasnya sudah diunggah.
    #[schema(
        example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b",
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    upload_slot_id: String,
}

/// Status pendaftaran dan verifikasi tenaga kesehatan pemanggil (US-202 AC2): status profil, jenis, klinik penaung,
/// dan status setiap dokumen wajib (nomor disamarkan, tanggal berakhir SIP, berkas, status pemeriksaan, alasan
/// penolakan).
#[utoipa::path(
    get,
    path = "/practitioner/v1/me/verification",
    tag = "verification",
    operation_id = "practitioner_verification_status_get",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Status verifikasi dan dokumen tenaga kesehatan pemanggil.", body = VerificationEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau tanpa bukti faktor kedua, sesi dicabut, atau aktivasi akun belum selesai (`2001`), atau akun nonaktif (`2004`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Profil tenaga kesehatan akun ini tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn verification_status(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = use_case::overview(&deps(&state), &principal)
        .await
        .and_then(|v| VerificationDto::from_view(v).map_err(dto_error));
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Slot unggah berkas dokumen izin (langkah 1 dari 3): berkas diunggah langsung ke object storage, lalu dikonfirmasi
/// lewat `POST /practitioner/v1/license-documents`. JPG/PNG paling besar 5.242.880 byte atau PDF paling besar
/// 10.485.760 byte.
#[utoipa::path(
    post,
    path = "/practitioner/v1/license-document-upload-slots",
    tag = "verification",
    operation_id = "practitioner_license_document_upload_slot_create",
    security(("bearer" = [])),
    request_body(content = LicenseSlotRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Slot unggah diterbitkan.", body = PractitionerUploadSlotEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau tanpa bukti faktor kedua, sesi dicabut, atau aktivasi akun belum selesai (`2001`), atau akun nonaktif (`2004`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Profil tenaga kesehatan akun ini tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3161: tenaga kesehatan sudah terverifikasi; dokumen tidak dapat diganti lewat jalur ini.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Ukuran melebihi 5.242.880 byte (foto) atau 10.485.760 byte (PDF), atau badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Jenis bukan image/jpeg, image/png, atau application/pdf, PDF belum didukung server, atau badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Kuota slot unggah per akun terlampaui (1006).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn create_slot(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<LicenseSlotRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = use_case::create_slot(
        &deps(&state),
        &principal,
        SLOT_ROUTE,
        req.content_type,
        req.size_bytes,
    )
    .await
    .and_then(|t| PractitionerUploadSlotDto::from_ticket(t).map_err(dto_error));
    match r {
        Ok(d) => no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengonfirmasi unggahan berkas dokumen izin (langkah 3 dari 3): isi berkas divalidasi (jenis dari isi, ukuran, PDF
/// diperiksa konten aktif) lalu dipasang sebagai berkas dokumen jenis itu menunggu pemeriksaan Verifikator. Dokumen yang
/// ditolak diperbaiki dengan mengunggah berkas baru.
#[utoipa::path(
    post,
    path = "/practitioner/v1/license-documents",
    tag = "verification",
    operation_id = "practitioner_license_document_confirm",
    security(("bearer" = [])),
    request_body(content = LicenseConfirmRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Berkas tercatat; status terbaru semua dokumen.", body = VerificationCreatedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau tanpa bukti faktor kedua, sesi dicabut, atau aktivasi akun belum selesai (`2001`), atau akun nonaktif (`2004`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Profil tidak ditemukan, atau slot unggah tidak ada, kedaluwarsa, sudah dipakai, atau milik akun lain (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3161: dokumen jenis itu sudah disetujui Verifikator atau tenaga kesehatan sudah terverifikasi; tanpa efek.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Berkas melebihi 5.242.880 byte (foto) atau 10.485.760 byte (PDF), atau badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Jenis berkas menurut isinya bukan JPG, PNG, atau PDF aman (PDF berkonten aktif, terenkripsi, atau rusak ditolak), atau badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Jenis dokumen atau ID slot tidak valid, atau berkas belum diunggah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn confirm_document(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<LicenseConfirmRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let slot = match Uuid::parse_str(&req.upload_slot_id) {
        Ok(s) => s,
        Err(_) => {
            return fail(
                &state,
                cid,
                SelfServiceError::Validation(vec![FieldError::new(
                    "upload_slot_id",
                    "invalid_format",
                    "ID slot unggah tidak valid",
                )]),
            );
        }
    };
    let r = use_case::confirm(
        &deps(&state),
        &principal,
        CONFIRM_ROUTE,
        req.document_type.as_str(),
        slot,
    )
    .await
    .and_then(|v| VerificationDto::from_view(v).map_err(dto_error));
    match r {
        Ok(d) => no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS_ROUTE: &str = "/practitioner/v1/me/verification";

    // trace: US-202 B2 (ADR-012 butir 1: setiap rute menyatakan kebijakannya; hanya akun tenaga kesehatan)
    #[test]
    fn route_constants_match_registered_paths_and_every_route_is_health_worker_only() {
        let router = router();
        let entries: Vec<_> = router.registry().iter().collect();
        assert_eq!(entries.len(), 3);
        let paths: Vec<String> = entries.iter().map(|((_, p), _)| p.to_string()).collect();
        for r in [STATUS_ROUTE, SLOT_ROUTE, CONFIRM_ROUTE] {
            assert!(paths.iter().any(|p| p == r), "{r}");
        }
        for ((_, path), policy) in entries {
            assert!(path.starts_with("/practitioner/v1/"), "{path}");
            assert_eq!(policy, &Policy::health_worker(), "{path}");
        }
    }

    #[test]
    fn dto_debug_hides_signed_urls_and_numbers() {
        let slot = PractitionerUploadSlotDto {
            upload_slot_id: "slot".to_string(),
            expires_at: "2030-01-01T00:00:00Z".to_string(),
            method: PractitionerUploadMethodDto::Post,
            url: "https://rahasia.example/bucket".to_string(),
            fields: vec![PractitionerNameValueDto {
                name: "x-amz-signature".to_string(),
                value: "tanda-tangan-rahasia".to_string(),
            }],
            headers: Vec::new(),
        };
        assert!(!format!("{slot:?}").contains("rahasia"));
        let doc = LicenseDocumentDto {
            document_type: LicenseDocumentTypeDto::Sip,
            number_last4: Some("9876".to_string()),
            expires_on: Some("2030-01-01".to_string()),
            file_uploaded: true,
            review_status: ReviewStatusDto::Rejected,
            rejection_reason: Some("alasan".to_string()),
        };
        assert!(!format!("{doc:?}").contains("9876"));
    }

    #[test]
    fn document_type_dto_round_trips_with_domain_codes() {
        for (dto, code) in [
            (LicenseDocumentTypeDto::Str, "str"),
            (LicenseDocumentTypeDto::Sip, "sip"),
        ] {
            assert_eq!(dto.as_str(), code);
            assert!(matches!(LicenseDocumentTypeDto::parse(code), Ok(k) if k.as_str() == code));
            assert!(use_case::parse_document_type(code).is_ok());
        }
        assert!(LicenseDocumentTypeDto::parse("assignment_letter").is_err());
    }
}
