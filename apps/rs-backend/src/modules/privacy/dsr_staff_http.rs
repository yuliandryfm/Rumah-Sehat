//! Handler permintaan hak subjek data sisi Petugas PDP (`/backoffice/v1/data-subject-requests`, US-1603). Setiap rute
//! berkebijakan `policy::privacy_officer` (hanya sub-peran Petugas PDP; sub-peran lain termasuk Super Admin `403`,
//! dicatat security log oleh middleware). Handler hanya mengurai DTO, memanggil satu fungsi service, dan memetakan hasil
//! ke envelope ADR-034. Respons tidak boleh disimpan cache (memuat data permintaan).

use super::dsr_domain::{Decision, RequestStatus};
use super::dsr_dto::DtoError;
use super::dsr_evidence::{self as evidence, SLOT_FIELD};
use super::dsr_service::Ctx;
use super::dsr_staff_dto::{
    DsrDecisionRequest, DsrEvidenceSlotRequest, DsrEvidenceUploadSlotDto,
    DsrEvidenceUploadSlotEnvelope, DsrEvidenceUrlDto, DsrEvidenceUrlEnvelope, DsrOutcomeDto,
    DsrQueueCountsDto, DsrQueueCountsEnvelope, DsrQueueParams, DsrQueueStatusDto,
    DsrRestrictionLiftRequest, DsrRestrictionLiftedDto, DsrRestrictionLiftedEnvelope,
    DsrStaffDetailDto, DsrStaffDetailEnvelope, DsrStaffListEnvelope, DsrStaffSummaryDto,
    DsrStatusChangedDto, DsrStatusChangedEnvelope, DsrUrgencyDto,
};
use super::dsr_staff_service::{self as svc, DecideInput, QueueInput, QueueStatus, UrgencyFilter};
use super::error::RequestError;
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::ErrorEnvelope;
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Json, Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::privacy_officer(), routes!(staff_queue))
        .routes(policy::privacy_officer(), routes!(staff_counts))
        .routes(policy::privacy_officer(), routes!(staff_detail))
        .routes(policy::privacy_officer(), routes!(staff_start))
        .routes(policy::privacy_officer(), routes!(staff_decide))
        .routes(policy::privacy_officer(), routes!(staff_lift_restriction))
        .routes(policy::privacy_officer(), routes!(staff_evidence_slot))
        .routes(policy::privacy_officer(), routes!(staff_evidence_download))
}

fn fail(state: &AppState, cid: CorrelationId, e: RequestError) -> Response {
    // Hanya nama bagian: tanpa keterangan, tanggapan, ID subjek, atau nomor permintaan di log.
    if let RequestError::Internal(what) = &e {
        tracing::error!(error = *what, "data_subject_request_staff_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn dto_error(_: DtoError) -> RequestError {
    RequestError::Internal("data_subject_request_staff_dto")
}

/// Dependensi use case; tanpa pemasangan `AppState::with_data_subject_requests` endpoint `503`.
fn ctx(state: &AppState) -> Result<Ctx<'_>, RequestError> {
    let keyring = state
        .data_subject_request_keyring()
        .ok_or(RequestError::Unavailable)?;
    Ok(Ctx {
        pool: state.pool(),
        clock: state.clock(),
        keyring,
    })
}

fn body_error(e: &JsonRejection) -> RequestError {
    match e {
        e if crate::http_support::json_body_too_large(e) => RequestError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => RequestError::UnsupportedMediaType,
        // Teks galat serde tidak diteruskan (dapat memuat potongan tanggapan).
        JsonRejection::JsonDataError(_) => RequestError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => RequestError::BadRequest,
    }
}

fn invalid(field: &str, message: &str) -> RequestError {
    RequestError::Validation(vec![FieldError::new(field, "invalid_format", message)])
}

/// ID di path yang bukan UUID = tidak ada (404).
fn path_id(raw: &str) -> Result<Uuid, RequestError> {
    Uuid::parse_str(raw).map_err(|_| RequestError::NotFound)
}

/// Nomor permintaan `DS-YYMMDD-XXXXXX` (huruf kecil dinormalkan ke besar; alfabet KEPUTUSAN-107).
fn request_number(raw: &str) -> Result<String, RequestError> {
    let n = raw.trim().to_ascii_uppercase();
    let b = n.as_bytes();
    let ok = b.len() == 16
        && n.starts_with("DS-")
        && b.get(3..9)
            .is_some_and(|d| d.iter().all(u8::is_ascii_digit))
        && b.get(9) == Some(&b'-')
        && b.get(10..).is_some_and(|s| {
            s.iter()
                .all(|c| c.is_ascii_digit() || (c.is_ascii_uppercase() && !b"ILOU".contains(c)))
        });
    if ok {
        Ok(n)
    } else {
        Err(invalid(
            "request_number",
            "Nomor permintaan berformat DS-YYMMDD-XXXXXX",
        ))
    }
}

macro_rules! tri {
    ($state:expr, $cid:expr, $e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return fail($state, $cid, e),
        }
    };
}

/// Antrean permintaan hak subjek data untuk Petugas PDP (US-1603 AC1, AC2). Bawaan: yang belum selesai, batas waktu
/// terdekat dulu, masing-masing dengan sisa waktu menuju batas 3 x 24 jam dan tanda mendesak (sisa 12 jam atau
/// kurang) atau lewat batas.
#[utoipa::path(
    get,
    path = "/backoffice/v1/data-subject-requests",
    tag = "data-subject-request",
    operation_id = "data_subject_request_staff_list",
    security(("bearer" = [])),
    params(DsrQueueParams),
    responses(
        (status = 200, description = "Antrean permintaan.", body = DsrStaffListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Petugas PDP.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid, termasuk tanda batas waktu untuk permintaan Selesai atau Ditolak.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn staff_queue(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    params: Result<Query<DsrQueueParams>, QueryRejection>,
) -> Response {
    let Query(p) = tri!(
        &state,
        cid,
        params.map_err(|_| invalid("$query", "Parameter tidak valid"))
    );
    let cursor = tri!(
        &state,
        cid,
        p.cursor
            .as_deref()
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|_| invalid("cursor", "Cursor tidak valid"))
    );
    let number = tri!(
        &state,
        cid,
        p.request_number.as_deref().map(request_number).transpose()
    );
    let status = match p.status {
        None | Some(DsrQueueStatusDto::Open) => QueueStatus::Open,
        Some(DsrQueueStatusDto::Received) => QueueStatus::Only(RequestStatus::Received),
        Some(DsrQueueStatusDto::InProgress) => QueueStatus::Only(RequestStatus::InProgress),
        Some(DsrQueueStatusDto::Completed) => QueueStatus::Only(RequestStatus::Completed),
        Some(DsrQueueStatusDto::Rejected) => QueueStatus::Only(RequestStatus::Rejected),
    };
    let urgency = tri!(
        &state,
        cid,
        match p.urgency {
            None => Ok(None),
            Some(DsrUrgencyDto::OnTrack) => Ok(Some(UrgencyFilter::OnTrack)),
            Some(DsrUrgencyDto::Urgent) => Ok(Some(UrgencyFilter::Urgent)),
            Some(DsrUrgencyDto::Overdue) => Ok(Some(UrgencyFilter::Overdue)),
            Some(DsrUrgencyDto::Closed) => Err(invalid(
                "urgency",
                "Tanda batas waktu: on_track, urgent, atau overdue",
            )),
        }
    );
    let c = tri!(&state, cid, ctx(&state));
    let (items, meta) = tri!(
        &state,
        cid,
        svc::queue(
            &c,
            QueueInput {
                status,
                urgency,
                request_type: p.request_type,
                request_number: number,
                cursor,
                limit: p.limit,
            },
        )
        .await
    );
    let data = tri!(
        &state,
        cid,
        items
            .into_iter()
            .map(DsrStaffSummaryDto::from_view)
            .collect::<Result<Vec<_>, _>>()
            .map_err(dto_error)
    );
    no_store(ApiSuccess(Success::page(data, meta).with_correlation_id(cid)).into_response())
}

/// Angka antrean yang belum selesai: Diterima, Diproses, mendesak, dan lewat batas (US-1603 AC1, AC2).
#[utoipa::path(
    get,
    path = "/backoffice/v1/data-subject-request-summary",
    tag = "data-subject-request",
    operation_id = "data_subject_request_staff_summary",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Angka antrean.", body = DsrQueueCountsEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Petugas PDP.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn staff_counts(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
) -> Response {
    let c = tri!(&state, cid, ctx(&state));
    let v = tri!(&state, cid, svc::queue_counts(&c).await);
    let dto = tri!(
        &state,
        cid,
        DsrQueueCountsDto::from_view(v).map_err(dto_error)
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

/// Detail permintaan untuk Petugas PDP: keterangan pemohon, bukti autentikasi ulang, riwayat status, dan tanggapan.
/// Pembukaannya dicatat di audit trail (E-05) sebelum data didekripsi.
#[utoipa::path(
    get,
    path = "/backoffice/v1/data-subject-requests/{request_id}",
    tag = "data-subject-request",
    operation_id = "data_subject_request_staff_get",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan (UUID).")),
    responses(
        (status = 200, description = "Detail permintaan.", body = DsrStaffDetailEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Petugas PDP.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Permintaan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn staff_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let id = tri!(&state, cid, path_id(&raw));
    let c = tri!(&state, cid, ctx(&state));
    let v = tri!(&state, cid, svc::staff_request(&c, &principal, id).await);
    let dto = tri!(
        &state,
        cid,
        DsrStaffDetailDto::from_view(v).map_err(dto_error)
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

/// Mulai memproses permintaan yang Diterima (`received → in_progress`); pasien melihat tahap "Diproses". Permintaan
/// yang tidak berstatus Diterima dijawab `409` `3005` tanpa efek.
#[utoipa::path(
    post,
    path = "/backoffice/v1/data-subject-requests/{request_id}/start",
    tag = "data-subject-request",
    operation_id = "data_subject_request_staff_start",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan (UUID).")),
    responses(
        (status = 200, description = "Permintaan berstatus Diproses.", body = DsrStatusChangedEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Petugas PDP, atau token CSRF tidak sah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Permintaan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "Permintaan tidak berstatus Diterima (3005).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn staff_start(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let id = tri!(&state, cid, path_id(&raw));
    let c = tri!(&state, cid, ctx(&state));
    let v = tri!(&state, cid, svc::start(&c, &principal, id).await);
    let dto = tri!(
        &state,
        cid,
        DsrStatusChangedDto::from_view(v).map_err(dto_error)
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

/// Menyelesaikan atau menolak permintaan yang sedang diproses dengan tanggapan tertulis kepada pasien (US-1603 AC3,
/// AC7). Penolakan wajib berkode alasan. Permintaan penghapusan belum dapat diselesaikan (US-1605 AC3). Tanggapan
/// tampil di detail permintaan pasien. Menyelesaikan permintaan penundaan/pembatasan atau keberatan menerapkan
/// "Pemrosesan dibatasi" pada akun pasien (US-1603 AC6); untuk subjek anggota keluarga belum tersedia (422).
#[utoipa::path(
    post,
    path = "/backoffice/v1/data-subject-requests/{request_id}/decision",
    tag = "data-subject-request",
    operation_id = "data_subject_request_staff_decide",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan (UUID).")),
    request_body(content = DsrDecisionRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Permintaan berstatus Selesai atau Ditolak; tanggapan tersimpan.", body = DsrStatusChangedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Petugas PDP, atau token CSRF tidak sah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Permintaan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "Permintaan tidak berstatus Diproses (3005).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789), atau berkas bukti melebihi batas ukuran.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON, atau isi berkas bukti bukan JPG/PNG/PDF aman.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Tanggapan kosong atau terlalu panjang, kode alasan tidak sesuai hasil, penghapusan yang belum dapat diselesaikan (erasure_blocked), pembatasan/keberatan atas subjek yang bukan pemilik akun (restriction_subject_not_account_owner), atau slot bukti tidak dapat dipakai: bukan milik pemanggil, kedaluwarsa, sudah dipakai, atau belum diunggah (evidence_upload_slot_id not_found).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn staff_decide(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<DsrDecisionRequest>, JsonRejection>,
) -> Response {
    let id = tri!(&state, cid, path_id(&raw));
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let decision = tri!(
        &state,
        cid,
        match (req.outcome, req.reason_code) {
            (DsrOutcomeDto::Completed, None) => Ok(Decision::Complete),
            (DsrOutcomeDto::Rejected, Some(r)) => Ok(Decision::Reject(r)),
            (DsrOutcomeDto::Completed, Some(_)) =>
                Err(RequestError::Validation(vec![FieldError::new(
                    "reason_code",
                    "not_applicable",
                    "Kode alasan hanya untuk penolakan",
                )])),
            (DsrOutcomeDto::Rejected, None) =>
                Err(RequestError::Validation(vec![FieldError::new(
                    "reason_code",
                    "required",
                    "Pilih alasan penolakan"
                )])),
        }
    );
    let evidence_slot = tri!(
        &state,
        cid,
        req.evidence_upload_slot_id
            .as_deref()
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|_| invalid(SLOT_FIELD, "ID slot bukti tidak valid"))
    );
    let c = tri!(&state, cid, ctx(&state));
    let v = tri!(
        &state,
        cid,
        svc::decide(
            &c,
            state.files(),
            &principal,
            id,
            DecideInput {
                decision,
                response: &req.response,
                evidence_upload_slot_id: evidence_slot,
            },
        )
        .await
    );
    let dto = tri!(
        &state,
        cid,
        DsrStatusChangedDto::from_view(v).map_err(dto_error)
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

/// Mencabut "Pemrosesan dibatasi" akun pasien lewat permintaan penundaan/pembatasan atau keberatan yang sudah Selesai
/// (US-1603 AC6), atas permintaan pasien atau setelah keberatan diputuskan. Akun kembali ke "Persetujuan ditarik" bila
/// persetujuan utama pasien sedang ditarik, selain itu Normal. Pencabutan tercatat di audit trail (E-13).
#[utoipa::path(
    post,
    path = "/backoffice/v1/data-subject-requests/{request_id}/restriction-lift",
    tag = "data-subject-request",
    operation_id = "data_subject_request_staff_lift_restriction",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan (UUID).")),
    request_body(content = DsrRestrictionLiftRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Pembatasan dicabut; status pemrosesan akun sesudahnya.", body = DsrRestrictionLiftedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Petugas PDP, atau token CSRF tidak sah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Permintaan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "Permintaan bukan penundaan/pembatasan atau keberatan yang Selesai atas pemilik akun, atau akun tidak sedang dibatasi (3005).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan tidak dikenal, atau \"keberatan sudah diputuskan\" untuk permintaan selain keberatan (not_applicable).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn staff_lift_restriction(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<DsrRestrictionLiftRequest>, JsonRejection>,
) -> Response {
    let id = tri!(&state, cid, path_id(&raw));
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let c = tri!(&state, cid, ctx(&state));
    let v = tri!(
        &state,
        cid,
        svc::lift_restriction(&c, &principal, id, req.reason).await
    );
    let dto = tri!(
        &state,
        cid,
        DsrRestrictionLiftedDto::from_view(v).map_err(dto_error)
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

/// Slot unggah berkas bukti pengerjaan (US-1603 AC7): JPG/PNG ≤ 5 MiB atau PDF ≤ 10 MiB; isinya diperiksa saat keputusan
/// dikirim dengan `evidence_upload_slot_id`.
#[utoipa::path(
    post,
    path = "/backoffice/v1/data-subject-request-evidence-upload-slots",
    tag = "data-subject-request",
    operation_id = "data_subject_request_evidence_upload_slot",
    security(("bearer" = [])),
    request_body(content = DsrEvidenceSlotRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Slot unggah.", body = DsrEvidenceUploadSlotEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Petugas PDP, atau token CSRF tidak sah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Ukuran yang dinyatakan melebihi batas.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Jenis berkas tidak didukung, atau badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Terlalu banyak slot unggah dalam satu jam.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn staff_evidence_slot(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<DsrEvidenceSlotRequest>, JsonRejection>,
) -> Response {
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let c = tri!(&state, cid, ctx(&state));
    let t = tri!(
        &state,
        cid,
        evidence::create_slot(
            &c,
            state.files(),
            &principal,
            req.content_type,
            req.size_bytes
        )
        .await
    );
    let dto = tri!(
        &state,
        cid,
        DsrEvidenceUploadSlotDto::from_ticket(t).map_err(dto_error)
    );
    no_store(ApiSuccess(Success::created(dto).with_correlation_id(cid)).into_response())
}

/// URL unduh berumur pendek untuk berkas bukti pengerjaan permintaan (US-1603 AC7). Pembukaan tercatat di audit trail
/// (E-05) sebelum URL diterbitkan. Permintaan tanpa bukti dijawab `404`.
#[utoipa::path(
    post,
    path = "/backoffice/v1/data-subject-requests/{request_id}/evidence-download-url",
    tag = "data-subject-request",
    operation_id = "data_subject_request_evidence_download_url",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan (UUID).")),
    responses(
        (status = 200, description = "URL unduh berumur pendek.", body = DsrEvidenceUrlEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Petugas PDP, atau token CSRF tidak sah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Permintaan tidak ada atau tanpa berkas bukti.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn staff_evidence_download(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let id = tri!(&state, cid, path_id(&raw));
    let c = tri!(&state, cid, ctx(&state));
    let t = tri!(
        &state,
        cid,
        evidence::download_url(&c, state.files(), &principal, id).await
    );
    let dto = tri!(
        &state,
        cid,
        DsrEvidenceUrlDto::from_ticket(t).map_err(dto_error)
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: skema fisik §8 (KEPUTUSAN-107): nomor DS-YYMMDD-XXXXXX, alfabet tanpa I, L, O, U
    #[test]
    fn request_number_filter_is_normalized_and_validated() {
        assert_eq!(
            request_number(" ds-270301-b7r1kc ").unwrap(),
            "DS-270301-B7R1KC"
        );
        for bad in [
            "DS-270301-B7R1K",
            "DS-27030A-B7R1KC",
            "DS-270301-B7R1KO",
            "XX-270301-B7R1KC",
            "DS-270301_B7R1KC",
        ] {
            assert!(request_number(bad).is_err(), "{bad}");
        }
    }
}
