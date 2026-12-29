//! Handler pesan hasil lab Partner Integration API v1 (US-901: PDF dan/atau nilai terstruktur, TD-1100; ADR-014 butir 2
//! "hasil lab ... PDF lewat URL unggah bertanda tangan", ADR-018). Modul kritis T1. Rekanan dari kredensial
//! ([`PartnerClient`]), tidak dari isi.
//!
//! 1. `POST /partner/v1/lab-result-files`: slot unggah PDF milik rekanan pemanggil (URL bertanda tangan berumur pendek,
//!    dibatasi jenis dan ukuran ≤ 10 MiB, NFR-SEC-08). Tanpa `Idempotency-Key`: slot bukan data bisnis, dan menyimpan
//!    jawabannya berarti menyimpan URL bertanda tangan (rahasia) di tabel kunci; kiriman ulang menghasilkan slot baru yang
//!    tidak terpakai dan dibersihkan otomatis (TD-17).
//! 2. `POST /partner/v1/lab-results`: hasil untuk satu pendaftaran lab milik rekanan pemanggil, merujuk slot yang sudah
//!    diunggah dan/atau membawa nilai per pemeriksaan (`tests[]`, DD A10.8). Urutan pesan masuk sama dengan pesan lain (batas laju, `Idempotency-Key`, JSON ≤ 512 KiB, validasi
//!    seluruh isian), lalu `integration_gateway::service::record_lab_result`.
//!
//! 3. `POST /partner/v1/corporate-lab-results` (US-1915 AC1): hasil yang sama bentuknya untuk satu peserta pesanan
//!    korporat yang dilaksanakan rekanan pemanggil, dirujuk dengan `participant_ref` dari pesan `order_scheduled`
//!    (US-1917). Slot PDF dari langkah 1. Peserta yang belum tertaut ke akun pasien ditolak `409` `3225` (PT-71, bawaan
//!    aman).
//!
//! Penolakan pesan rekanan terautentikasi dicatat di `integration_error_log` tanpa nilai pesan (US-1402 AC2).

use super::error::GatewayError;
use super::http::{
    Inbound, accepted, no_store, parse, rate_limit, read_message, read_unkeyed, reject, services,
};
use super::service::{
    self, Idempotency, LabMessageTarget, LabResultDeps, LabResultMessage, lab_file_error,
};
use crate::app::AppState;
use crate::http_support::ApiSuccess;
use crate::modules::lab_result::api as lab;
use crate::modules::platform::api::{
    self as platform, PartnerUploadSlotRequest, UploadInstruction, UploadPurpose, UploadTicket,
};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PartnerClient, Policy, PolicyRouter};
use axum::Extension;
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::{Deserialize, Serialize};
use std::fmt;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use utoipa_axum::routes;

/// Path slot unggah PDF hasil lab.
pub(super) const LAB_RESULT_FILES_ROUTE: &str = "/partner/v1/lab-result-files";
/// Path pesan hasil lab.
pub(super) const LAB_RESULTS_ROUTE: &str = "/partner/v1/lab-results";
/// Path pesan hasil lab peserta pesanan korporat (US-1915).
pub(super) const CORPORATE_LAB_RESULTS_ROUTE: &str = "/partner/v1/corporate-lab-results";

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(Policy::partner_client(), routes!(lab_result_file_slot))
        .routes(Policy::partner_client(), routes!(lab_result))
        .routes(Policy::partner_client(), routes!(corporate_lab_result))
}

/// Permintaan slot unggah PDF hasil lab.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct LabResultFileSlotRequest {
    /// Jenis yang dinyatakan: hanya `application/pdf` (isi tetap diperiksa saat hasil dikirim).
    #[schema(example = "application/pdf")]
    content_type: String,
    /// Ukuran berkas (byte), 1-10.485.760.
    #[schema(example = 204800, minimum = 1, maximum = 10485760)]
    size_bytes: u64,
}

/// Pasangan nama-nilai (field formulir POST atau header PUT); bagian dari tanda tangan URL unggah: tanpa `Debug`.
#[derive(Serialize, ToSchema)]
pub(super) struct PartnerNameValueDto {
    name: String,
    value: String,
}

/// Cara unggah langsung ke object storage.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PartnerUploadMethodDto {
    /// `multipart/form-data` POST ke `url` dengan semua `fields`, berkas sebagai field `file` terakhir.
    Post,
    /// `PUT` ke `url` dengan `headers` persis.
    Put,
}

/// Slot unggah yang diterbitkan. `url`, `fields`, dan `headers` rahasia berumur pendek: jangan dicatat.
#[derive(Serialize, ToSchema)]
pub(super) struct PartnerUploadSlotDto {
    /// ID slot; dikirim di `POST /partner/v1/lab-results` setelah berkas diunggah.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    upload_slot_id: String,
    /// Kedaluwarsa slot dan URL.
    #[schema(format = DateTime, example = "2027-03-01T02:10:00Z")]
    expires_at: String,
    method: PartnerUploadMethodDto,
    url: String,
    /// Field formulir (POST); kosong untuk PUT.
    fields: Vec<PartnerNameValueDto>,
    /// Header wajib (PUT); kosong untuk POST.
    headers: Vec<PartnerNameValueDto>,
}

impl fmt::Debug for PartnerUploadSlotDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PartnerUploadSlotDto")
            .field("upload_slot_id", &self.upload_slot_id)
            .field("expires_at", &self.expires_at)
            .field("method", &self.method)
            .field("url", &"[REDACTED]")
            .field("fields", &"[REDACTED]")
            .field("headers", &"[REDACTED]")
            .finish()
    }
}

fn pairs(v: Vec<(String, String)>) -> Vec<PartnerNameValueDto> {
    v.into_iter()
        .map(|(name, value)| PartnerNameValueDto { name, value })
        .collect()
}

impl PartnerUploadSlotDto {
    fn from_ticket(t: UploadTicket) -> Result<Self, GatewayError> {
        let (method, url, fields, headers) = match t.instruction {
            UploadInstruction::Post { url, fields } => {
                (PartnerUploadMethodDto::Post, url, pairs(fields), Vec::new())
            }
            UploadInstruction::Put { url, headers } => {
                (PartnerUploadMethodDto::Put, url, Vec::new(), pairs(headers))
            }
        };
        Ok(Self {
            upload_slot_id: t.upload_slot_id.hyphenated().to_string(),
            expires_at: t
                .expires_at
                .format(&Rfc3339)
                .map_err(|_| GatewayError::Internal("expires_at_format"))?,
            method,
            url,
            fields,
            headers,
        })
    }
}

envelope_schema!(
    /// Slot unggah PDF hasil lab.
    PartnerUploadSlotEnvelope {
        data: PartnerUploadSlotDto,
        created
    }
);

/// Satu pemeriksaan (DD A10.8 `tests[]`). Nilai dan nilai rujukan dikirim sebagai teks persis dari sistem lab.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct LabTestRequest {
    /// Sistem kode pemeriksaan, disarankan LOINC `http://loinc.org` (ADR-020 butir 5); wajib bersama `code`. 1-255
    /// karakter tanpa spasi.
    #[serde(default)]
    #[schema(max_length = 255, example = "http://loinc.org")]
    code_system: Option<String>,
    /// Kode pemeriksaan dalam `code_system`; wajib bersama `code_system`. 1-64 karakter tanpa spasi.
    #[serde(default)]
    #[schema(max_length = 64, example = "718-7")]
    code: Option<String>,
    /// Nama pemeriksaan yang ditampilkan ke pasien, 1-200 karakter.
    #[schema(max_length = 200, example = "Hemoglobin")]
    display: String,
    /// Nilai hasil, 1-500 karakter (angka atau teks, mis. `13,5`, `<0,5`, `Negatif`).
    #[schema(max_length = 500, example = "13,5")]
    value: String,
    /// Satuan, 1-50 karakter.
    #[serde(default)]
    #[schema(max_length = 50, example = "g/dL")]
    unit: Option<String>,
    /// Nilai rujukan, 1-200 karakter.
    #[serde(default)]
    #[schema(max_length = 200, example = "12-16")]
    reference_range: Option<String>,
}

/// Nilai hasil adalah data kesehatan: `Debug` tanpa isi.
impl fmt::Debug for LabTestRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LabTestRequest").finish_non_exhaustive()
    }
}

/// Hasil lab satu pendaftaran lab: PDF (`upload_slot_id`) dan/atau nilai per pemeriksaan (`tests`), minimal salah
/// satu. Setiap pesan berisi hasil lengkap versinya (koreksi tidak digabung dengan versi sebelumnya). Tanpa
/// `partner_id`: rekanan dari kredensial.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct LabResultRequest {
    /// Nomor pesanan Ruang Sehat untuk pendaftaran lab milik rekanan ini.
    #[schema(
        pattern = "^RS-[0-9]{6}-[0-9A-HJKMNP-TV-Z]{6}$",
        example = "RS-270301-7KQ2MX"
    )]
    order_number: String,
    /// ID hasil di sistem lab (unik per pendaftaran). Mengirim ID yang sama lagi = koreksi hasil itu.
    #[schema(pattern = "^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$", example = "HSL-0001")]
    external_result_id: String,
    /// Slot dari `POST /partner/v1/lab-result-files` yang berkas PDF-nya sudah diunggah. Opsional bila `tests` dikirim.
    #[serde(default)]
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    upload_slot_id: Option<String>,
    /// Nilai per pemeriksaan, 1-200 butir sesuai urutan tampil. Opsional bila `upload_slot_id` dikirim. Disimpan
    /// terenkripsi.
    #[serde(default)]
    #[schema(max_items = 200)]
    tests: Option<Vec<LabTestRequest>>,
    /// Wajib untuk koreksi (hasil dengan `external_result_id` ini sudah pernah dikirim), dilarang untuk hasil baru;
    /// 1-500 karakter. Disimpan terenkripsi.
    #[serde(default)]
    #[schema(max_length = 500, example = "Koreksi satuan hemoglobin")]
    correction_reason: Option<String>,
}

/// Hasil lab satu peserta pesanan korporat yang dilaksanakan rekanan ini (US-1915): bentuk sama dengan
/// `POST /partner/v1/lab-results`, sasaran `participant_ref`. Tanpa `partner_id`: rekanan dari kredensial.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateLabResultRequest {
    /// `participants[].participant_ref` dari pesan `order_scheduled` (ID peserta dalam pesanan itu).
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    participant_ref: String,
    /// ID hasil di sistem lab (unik per peserta pesanan). Mengirim ID yang sama lagi = koreksi hasil itu.
    #[schema(pattern = "^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$", example = "HSL-0001")]
    external_result_id: String,
    /// Slot dari `POST /partner/v1/lab-result-files` yang berkas PDF-nya sudah diunggah. Opsional bila `tests` dikirim.
    #[serde(default)]
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    upload_slot_id: Option<String>,
    /// Nilai per pemeriksaan, 1-200 butir sesuai urutan tampil. Opsional bila `upload_slot_id` dikirim. Disimpan
    /// terenkripsi.
    #[serde(default)]
    #[schema(max_items = 200)]
    tests: Option<Vec<LabTestRequest>>,
    /// Wajib untuk koreksi (hasil dengan `external_result_id` ini sudah pernah dikirim untuk peserta ini), dilarang
    /// untuk hasil baru; 1-500 karakter. Disimpan terenkripsi.
    #[serde(default)]
    #[schema(max_length = 500, example = "Koreksi satuan hemoglobin")]
    correction_reason: Option<String>,
}

/// Hasil peserta yang tersimpan (kiriman ulang dengan kunci yang sama mengembalikan isi yang sama). Tanpa data pribadi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateLabResultReceivedDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    participant_ref: String,
    #[schema(example = "HSL-0001")]
    external_result_id: String,
    /// Versi tersimpan: 1 = hasil baru, lebih dari 1 = koreksi.
    #[schema(example = 1, minimum = 1)]
    version: i32,
    /// Waktu pesan diterima (jam server).
    #[schema(format = DateTime, example = "2027-03-01T02:05:00Z")]
    received_at: String,
}

envelope_schema!(
    /// Hasil lab peserta yang tersimpan.
    CorporateLabResultReceivedEnvelope {
        data: CorporateLabResultReceivedDto
    }
);

/// Hasil yang tersimpan (kiriman ulang dengan kunci yang sama mengembalikan isi yang sama). Tanpa data pribadi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct LabResultReceivedDto {
    #[schema(example = "RS-270301-7KQ2MX")]
    order_number: String,
    #[schema(example = "HSL-0001")]
    external_result_id: String,
    /// Versi tersimpan: 1 = hasil baru, lebih dari 1 = koreksi.
    #[schema(example = 1, minimum = 1)]
    version: i32,
    /// Waktu pesan diterima (jam server).
    #[schema(format = DateTime, example = "2027-03-01T02:05:00Z")]
    received_at: String,
}

envelope_schema!(
    /// Hasil lab yang tersimpan.
    LabResultReceivedEnvelope {
        data: LabResultReceivedDto
    }
);

fn valid_order_number(v: &str) -> bool {
    let b = v.as_bytes();
    b.len() == 16
        && v.starts_with("RS-")
        && b.get(9) == Some(&b'-')
        && b.get(3..9)
            .is_some_and(|d| d.iter().all(u8::is_ascii_digit))
        && b.get(10..).is_some_and(|c| {
            c.iter().all(|x| {
                x.is_ascii_digit()
                    || (x.is_ascii_uppercase() && !matches!(x, b'I' | b'L' | b'O' | b'U'))
            })
        })
}

/// Validasi seluruh isian; satu isian salah menolak seluruh pesan (ADR-014 butir 4).
fn validate(req: LabResultRequest) -> Result<LabResultMessage, GatewayError> {
    let mut errors = Vec::new();
    if !valid_order_number(&req.order_number) {
        errors.push(FieldError::new(
            "order_number",
            "invalid_format",
            "Nomor pesanan berbentuk RS-YYMMDD-XXXXXX",
        ));
    }
    validate_body(
        errors,
        LabMessageTarget::LabOrder(req.order_number),
        Body {
            external_result_id: req.external_result_id,
            upload_slot_id: req.upload_slot_id,
            tests: req.tests,
            correction_reason: req.correction_reason,
        },
    )
}

/// Validasi pesan hasil peserta korporat (US-1915); isian selain sasaran sama dengan [`validate`].
fn validate_corporate(req: CorporateLabResultRequest) -> Result<LabResultMessage, GatewayError> {
    let mut errors = Vec::new();
    let target = match Uuid::parse_str(&req.participant_ref) {
        Ok(id) => id,
        Err(_) => {
            errors.push(FieldError::new(
                "participant_ref",
                "invalid_format",
                "Rujukan peserta bukan UUID",
            ));
            Uuid::nil()
        }
    };
    validate_body(
        errors,
        LabMessageTarget::CorporateParticipant(target),
        Body {
            external_result_id: req.external_result_id,
            upload_slot_id: req.upload_slot_id,
            tests: req.tests,
            correction_reason: req.correction_reason,
        },
    )
}

/// Isian hasil selain sasaran.
struct Body {
    external_result_id: String,
    upload_slot_id: Option<String>,
    tests: Option<Vec<LabTestRequest>>,
    correction_reason: Option<String>,
}

/// Validasi isian hasil selain sasaran; `errors` = galat sasaran yang sudah ditemukan (dilaporkan bersama).
fn validate_body(
    mut errors: Vec<FieldError>,
    target: LabMessageTarget,
    req: Body,
) -> Result<LabResultMessage, GatewayError> {
    if !lab::valid_external_result_id(&req.external_result_id) {
        errors.push(FieldError::new(
            "external_result_id",
            "invalid_format",
            "ID hasil 1-64 karakter huruf, angka, atau . _ : -",
        ));
    }
    let slot = match req.upload_slot_id.as_deref().map(Uuid::parse_str) {
        None => Some(None),
        Some(Ok(id)) => Some(Some(id)),
        Some(Err(_)) => {
            errors.push(FieldError::new(
                "upload_slot_id",
                "invalid_format",
                "ID slot unggah harus UUID",
            ));
            None
        }
    };
    if req.upload_slot_id.is_none() && req.tests.is_none() {
        // US-901 AC1: PDF dan/atau nilai terstruktur, minimal salah satu.
        errors.push(FieldError::new(
            "tests",
            "required",
            "Kirim PDF (upload_slot_id) dan/atau nilai pemeriksaan (tests)",
        ));
    }
    let tests = match req.tests.map(|tests| {
        lab::normalize_tests(
            tests
                .into_iter()
                .map(|t| lab::LabTest {
                    code_system: t.code_system,
                    code: t.code,
                    display: t.display,
                    value: t.value,
                    unit: t.unit,
                    reference_range: t.reference_range,
                })
                .collect(),
        )
    }) {
        None => None,
        Some(Ok(t)) => Some(t),
        Some(Err(e)) => {
            errors.extend(e);
            None
        }
    };
    let reason = match req
        .correction_reason
        .as_deref()
        .map(lab::normalize_correction_reason)
    {
        None => None,
        Some(Ok(r)) => Some(r),
        Some(Err(e)) => {
            errors.push(e);
            None
        }
    };
    match slot {
        Some(upload_slot_id) if errors.is_empty() => Ok(LabResultMessage {
            target,
            external_result_id: req.external_result_id,
            upload_slot_id,
            correction_reason: reason,
            tests,
        }),
        _ => Err(GatewayError::Validation(errors)),
    }
}

macro_rules! tri {
    ($state:expr, $cid:expr, $client:expr, $kind:expr, $e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return reject($state, $cid, $client, $kind, e).await,
        }
    };
}

/// Slot unggah PDF hasil lab milik rekanan pemanggil (US-901; ADR-014 butir 2, ADR-018 butir 2). Unggah berkas langsung
/// ke `url` sebelum slot kedaluwarsa, lalu kirim `POST /partner/v1/lab-results` dengan `upload_slot_id`. Isi diperiksa
/// saat hasil dikirim (jenis dari isi, ukuran, PDF berkonten aktif ditolak).
#[utoipa::path(
    post,
    path = "/partner/v1/lab-result-files",
    tag = "partner-lab-results",
    operation_id = "partner_lab_result_file_slot_create",
    security(("bearer" = [])),
    request_body(content = LabResultFileSlotRequest, content_type = "application/json", description = "Maks. 524.288 byte."),
    responses(
        (status = 201, description = "Slot unggah diterbitkan.", body = PartnerUploadSlotEnvelope, content_type = "application/json"),
        (status = 400, description = "1003: JSON tidak sah atau badan tidak terbaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "2001: token tidak sah, bukan realm integrasi, atau klien tidak aktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: Partner Integration API tidak diaktifkan di lingkungan ini.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan melebihi 524.288 byte, atau ukuran berkas yang dinyatakan melebihi 10.485.760 byte.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "1004: Content-Type bukan application/json, atau jenis berkas yang dinyatakan bukan application/pdf.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: isian tidak valid (ukuran 0).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "1006: batas laju klien terlampaui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "9001: galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn lab_result_file_slot(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    client: PartnerClient,
    request: Request,
) -> Response {
    const KIND: &str = "lab_result_file";
    let services = tri!(&state, cid, &client, KIND, services(&state));
    tri!(
        &state,
        cid,
        &client,
        KIND,
        rate_limit(services, &client, LAB_RESULT_FILES_ROUTE)
    );
    let body = tri!(
        &state,
        cid,
        &client,
        KIND,
        read_unkeyed(services, request).await
    );
    let req: LabResultFileSlotRequest = tri!(&state, cid, &client, KIND, parse(&body));
    let ticket = tri!(
        &state,
        cid,
        &client,
        KIND,
        platform::create_partner_upload_slot(
            state.pool(),
            state.clock(),
            state.files(),
            PartnerUploadSlotRequest {
                owner_partner_id: client.partner_id(),
                purpose: UploadPurpose::LabResultPdf,
                content_type: req.content_type,
                size_bytes: req.size_bytes,
            },
        )
        .await
        .map_err(lab_file_error)
    );
    let dto = tri!(
        &state,
        cid,
        &client,
        KIND,
        PartnerUploadSlotDto::from_ticket(ticket)
    );
    no_store(ApiSuccess(Success::created(dto).with_correlation_id(cid)).into_response())
}

/// Hasil lab berupa PDF dan/atau nilai per pemeriksaan untuk satu pendaftaran lab milik rekanan pemanggil (US-901
/// AC1-AC3, TD-1100). Hasil hanya diterima untuk
/// pendaftaran yang sudah dibayar dan belum batal ("Terkonfirmasi", "Check-in", atau "Selesai"); nomor pesanan yang
/// tidak dikenal, milik rekanan lain, atau bukan pendaftaran lab dijawab sama (ADR-014 butir 3). `external_result_id`
/// yang sudah pernah dikirim = koreksi (versi baru, alasan wajib); versi lama tetap tersimpan dan ditandai sudah
/// dikoreksi. Pasien diberi tahu tanpa nilai hasil (AB-73). Wajib `Idempotency-Key`: kiriman ulang dengan kunci dan isi
/// sama mengembalikan hasil sama tanpa versi kedua.
#[utoipa::path(
    post,
    path = "/partner/v1/lab-results",
    tag = "partner-lab-results",
    operation_id = "partner_lab_result_create",
    security(("bearer" = [])),
    params(
        ("Idempotency-Key" = String, Header, description = "Kunci unik per pesan dari rekanan: 1-128 karakter ASCII terlihat. Dipakai ulang hanya untuk mengirim ulang pesan yang sama.")
    ),
    request_body(content = LabResultRequest, content_type = "application/json", description = "Maks. 524.288 byte."),
    responses(
        (status = 200, description = "Hasil tersimpan (atau kiriman ulang pesan yang sama).", body = LabResultReceivedEnvelope, content_type = "application/json"),
        (status = 400, description = "1003: JSON tidak sah, Idempotency-Key tidak ada atau tidak sah, atau badan tidak terbaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "2001: token tidak sah, bukan realm integrasi, atau klien tidak aktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: Partner Integration API tidak diaktifkan di lingkungan ini.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3006: Idempotency-Key sudah dipakai dengan isi berbeda. 3225: pendaftaran belum atau tidak lagi menerima hasil (belum dibayar, kedaluwarsa, dibatalkan, pasien tidak hadir).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan melebihi 524.288 byte, atau berkas di slot melebihi 10.485.760 byte (slot tidak dapat dipakai lagi).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "1004: Content-Type bukan application/json, atau isi berkas bukan PDF yang aman (bukan PDF, terenkripsi, atau berkonten aktif; slot tidak dapat dipakai lagi).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: isian tidak valid (nomor pesanan tidak dikenal untuk rekanan ini, slot tidak dikenal/sudah dipakai/kedaluwarsa/belum diunggah, PDF dan nilai pemeriksaan sama-sama tidak dikirim, nilai pemeriksaan tidak valid dengan field `tests[i].<isian>`, alasan koreksi wajib atau dilarang).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "1006: batas laju klien terlampaui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "9001: galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia, atau slot sedang diproses pesan lain (misalnya kiriman bersamaan); kirim ulang dengan kunci dan slot yang sama. Slot tetap dapat dipakai selama belum kedaluwarsa.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn lab_result(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    client: PartnerClient,
    request: Request,
) -> Response {
    const KIND: &str = "lab_result";
    let services = tri!(&state, cid, &client, KIND, services(&state));
    tri!(
        &state,
        cid,
        &client,
        KIND,
        rate_limit(services, &client, LAB_RESULTS_ROUTE)
    );
    let inbound: Inbound = tri!(
        &state,
        cid,
        &client,
        KIND,
        read_message(services, request).await
    );
    let req: LabResultRequest = tri!(&state, cid, &client, KIND, parse(&inbound.body));
    let msg = tri!(&state, cid, &client, KIND, validate(req));
    let keyring = tri!(
        &state,
        cid,
        &client,
        KIND,
        state.lab_result_keyring().ok_or(GatewayError::Unavailable)
    );
    let data = tri!(
        &state,
        cid,
        &client,
        KIND,
        service::record_lab_result(
            state.pool(),
            state.clock(),
            LabResultDeps {
                storage: state.files(),
                keyring,
            },
            &client,
            Idempotency {
                key: &inbound.key,
                request_hash: inbound.hash,
            },
            msg,
        )
        .await
    );
    accepted(&state, cid, &client, data).await
}

/// Hasil lab berupa PDF dan/atau nilai per pemeriksaan untuk satu peserta pesanan korporat yang dilaksanakan rekanan
/// pemanggil (US-1915 AC1; alur US-901). Peserta dirujuk dengan `participant_ref` dari webhook
/// `order_scheduled`/`order_rescheduled`; rujukan yang tidak dikenal, peserta pesanan rekanan lain, atau peserta yang
/// sudah dihapus dijawab sama (ADR-014 butir 3). Hasil hanya diterima bila pesanan Terjadwal atau Selesai DAN peserta
/// sudah menautkan undangannya ke akun pasien Ruang Sehat; peserta yang belum tertaut ditolak `409` `3225` tanpa efek
/// (hasil tetap di sistem klinik). Hasil yang diterima disimpan, tetapi
/// tampil di akun peserta hanya selama kehadirannya tercatat `attended` dengan `identity_confirmed: true` di
/// `POST /partner/v1/corporate-attendance`. HR perusahaan tidak pernah menerima hasil lengkap. `external_result_id` yang
/// sudah pernah dikirim untuk peserta ini = koreksi (versi baru, alasan wajib). Wajib `Idempotency-Key`.
#[utoipa::path(
    post,
    path = "/partner/v1/corporate-lab-results",
    tag = "partner-lab-results",
    operation_id = "partner_corporate_lab_result_create",
    security(("bearer" = [])),
    params(
        ("Idempotency-Key" = String, Header, description = "Kunci unik per pesan dari rekanan: 1-128 karakter ASCII terlihat. Dipakai ulang hanya untuk mengirim ulang pesan yang sama.")
    ),
    request_body(content = CorporateLabResultRequest, content_type = "application/json", description = "Maks. 524.288 byte."),
    responses(
        (status = 200, description = "Hasil tersimpan (atau kiriman ulang pesan yang sama).", body = CorporateLabResultReceivedEnvelope, content_type = "application/json"),
        (status = 400, description = "1003: JSON tidak sah, Idempotency-Key tidak ada atau tidak sah, atau badan tidak terbaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "2001: token tidak sah, bukan realm integrasi, atau klien tidak aktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: Partner Integration API tidak diaktifkan di lingkungan ini.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3006: Idempotency-Key sudah dipakai dengan isi berbeda. 3225: pesanan peserta belum Terjadwal atau Selesai, peserta belum menautkan undangannya ke akun pasien, atau wadah hasil sudah dimusnahkan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan melebihi 524.288 byte, atau berkas di slot melebihi 10.485.760 byte (slot tidak dapat dipakai lagi).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "1004: Content-Type bukan application/json, atau isi berkas bukan PDF yang aman (slot tidak dapat dipakai lagi).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: isian tidak valid (rujukan peserta bukan UUID atau tidak dikenal untuk rekanan ini, slot tidak dikenal/sudah dipakai/kedaluwarsa/belum diunggah, PDF dan nilai pemeriksaan sama-sama tidak dikirim, nilai pemeriksaan tidak valid dengan field `tests[i].<isian>`, alasan koreksi wajib atau dilarang).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "1006: batas laju klien terlampaui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "9001: galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia, atau slot sedang diproses pesan lain; kirim ulang dengan kunci dan slot yang sama.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn corporate_lab_result(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    client: PartnerClient,
    request: Request,
) -> Response {
    const KIND: &str = "corporate_lab_result";
    let services = tri!(&state, cid, &client, KIND, services(&state));
    tri!(
        &state,
        cid,
        &client,
        KIND,
        rate_limit(services, &client, CORPORATE_LAB_RESULTS_ROUTE)
    );
    let inbound: Inbound = tri!(
        &state,
        cid,
        &client,
        KIND,
        read_message(services, request).await
    );
    let req: CorporateLabResultRequest = tri!(&state, cid, &client, KIND, parse(&inbound.body));
    let msg = tri!(&state, cid, &client, KIND, validate_corporate(req));
    let keyring = tri!(
        &state,
        cid,
        &client,
        KIND,
        state.lab_result_keyring().ok_or(GatewayError::Unavailable)
    );
    let data = tri!(
        &state,
        cid,
        &client,
        KIND,
        service::record_lab_result(
            state.pool(),
            state.clock(),
            LabResultDeps {
                storage: state.files(),
                keyring,
            },
            &client,
            Idempotency {
                key: &inbound.key,
                request_hash: inbound.hash,
            },
            msg,
        )
        .await
    );
    accepted(&state, cid, &client, data).await
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-1915 AC1 (bentuk pesan peserta; negatif: rujukan bukan UUID dilaporkan bersama isian lain)
    #[test]
    fn corporate_message_needs_a_participant_uuid() {
        let ok = validate_corporate(CorporateLabResultRequest {
            participant_ref: "01890a5d-ac96-774b-bcce-b302099a8057".into(),
            external_result_id: "HSL-1".into(),
            upload_slot_id: None,
            tests: Some(vec![hb()]),
            correction_reason: None,
        })
        .unwrap();
        assert!(matches!(
            ok.target,
            LabMessageTarget::CorporateParticipant(_)
        ));
        let Err(GatewayError::Validation(errors)) = validate_corporate(CorporateLabResultRequest {
            participant_ref: "RS-270301-7KQ2MX".into(),
            external_result_id: " ".into(),
            upload_slot_id: None,
            tests: None,
            correction_reason: None,
        }) else {
            panic!("harus 422");
        };
        let fields: Vec<&str> = errors.iter().map(|e| e.field.as_str()).collect();
        assert_eq!(
            fields,
            vec!["participant_ref", "external_result_id", "tests"]
        );
    }

    // trace: ck_patient_order_order_number (KEPUTUSAN-107)
    #[test]
    fn order_number_shape() {
        assert!(valid_order_number("RS-270301-7KQ2MX"));
        assert!(!valid_order_number("RS-270301-7KQ2MI"));
        assert!(!valid_order_number("RS-27030X-7KQ2MX"));
        assert!(!valid_order_number("rs-270301-7KQ2MX"));
        assert!(!valid_order_number("RS-270301-7KQ2M"));
        assert!(!valid_order_number("RS-270301_7KQ2MX"));
    }

    // trace: ADR-014 butir 4 (seluruh isian divalidasi; satu salah menolak seluruh pesan)
    #[test]
    fn all_field_errors_are_reported_together() {
        let req = LabResultRequest {
            order_number: "x".into(),
            external_result_id: " ".into(),
            upload_slot_id: Some("bukan-uuid".into()),
            tests: Some(vec![LabTestRequest {
                code_system: None,
                code: None,
                display: "Hemoglobin".into(),
                value: " ".into(),
                unit: None,
                reference_range: None,
            }]),
            correction_reason: Some("  ".into()),
        };
        let Err(GatewayError::Validation(errors)) = validate(req) else {
            panic!("harus 422");
        };
        let fields: Vec<&str> = errors.iter().map(|e| e.field.as_str()).collect();
        assert_eq!(
            fields,
            vec![
                "order_number",
                "external_result_id",
                "upload_slot_id",
                "tests[0].value",
                "correction_reason"
            ]
        );
    }

    fn minimal(slot: Option<&str>, tests: Option<Vec<LabTestRequest>>) -> LabResultRequest {
        LabResultRequest {
            order_number: "RS-270301-7KQ2MX".into(),
            external_result_id: "HSL-1".into(),
            upload_slot_id: slot.map(Into::into),
            tests,
            correction_reason: None,
        }
    }

    fn hb() -> LabTestRequest {
        LabTestRequest {
            code_system: Some("http://loinc.org".into()),
            code: Some("718-7".into()),
            display: " Hemoglobin ".into(),
            value: "13,5".into(),
            unit: Some("g/dL".into()),
            reference_range: None,
        }
    }

    // trace: US-901 AC1 (PDF dan/atau nilai terstruktur, minimal salah satu), TD-1100
    #[test]
    fn pdf_or_values_or_both_but_not_neither() {
        let slot = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
        let only_pdf = validate(minimal(Some(slot), None)).unwrap();
        assert!(only_pdf.upload_slot_id.is_some() && only_pdf.tests.is_none());
        let only_values = validate(minimal(None, Some(vec![hb()]))).unwrap();
        assert!(only_values.upload_slot_id.is_none());
        assert_eq!(only_values.tests.as_ref().unwrap()[0].display, "Hemoglobin");
        assert!(validate(minimal(Some(slot), Some(vec![hb()]))).is_ok());
        let Err(GatewayError::Validation(errors)) = validate(minimal(None, None)) else {
            panic!("harus 422");
        };
        assert_eq!(errors[0].field, "tests");
        let Err(GatewayError::Validation(errors)) = validate(minimal(None, Some(Vec::new())))
        else {
            panic!("harus 422");
        };
        assert_eq!(errors[0].field, "tests");
    }
}
