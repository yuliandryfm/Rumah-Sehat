//! Handler tiket keluhan: sisi pasien (`/patient/v1/complaints`, US-1103) dan sisi Layanan Pelanggan
//! (`/backoffice/v1/complaints`, US-1104). Setiap rute berkebijakan (`policy.rs`); token, status akun, sesi, dan
//! sub-peran ditegakkan middleware crate `authz` sebelum handler. Handler hanya mengurai DTO, memanggil satu
//! fungsi service, dan memetakan hasil ke envelope ADR-034. Respons berisi teks pesan tidak boleh disimpan cache.
//! Lampiran foto (US-1103 AC1): slot unggah foto, ID slot di pengajuan/balasan, dan URL unduh berumur pendek per foto
//! untuk pasien pemilik tiket dan Layanan Pelanggan (E-05).

use super::complaint_attachment as photos;
use super::complaint_dto::{
    BodyRequest, ChangeStatusRequest, ComplaintPatientReplyRequest, ComplaintPhotoSlotDto,
    ComplaintPhotoSlotEnvelope, ComplaintPhotoSlotRequest, ComplaintPhotoUrlDto,
    ComplaintPhotoUrlEnvelope, CreateComplaintRequest, ForwardRequest, MessageCreatedDto,
    MessageCreatedEnvelope, PageParams, PatientTicketDto, PatientTicketEnvelope, QueueParams,
    ReplyDto, ReplyEnvelope, StaffTicketDto, StaffTicketEnvelope, StatusChangedDto,
    StatusChangedEnvelope, TicketCreatedDto, TicketCreatedEnvelope, TicketListEnvelope,
    TicketSummaryDto,
};
use super::complaint_service::{self as svc, Ctx};
use super::error::ContentError;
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
use envelope::{FieldError, Meta, Success};
use foundation::{CorrelationId, Uuid};
use utoipa_axum::routes;

pub(super) fn patient_router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(
            policy::complaint_patient(),
            routes!(patient_list, patient_create),
        )
        .routes(policy::complaint_patient(), routes!(patient_detail))
        .routes(policy::complaint_patient(), routes!(patient_reply))
        .routes(policy::complaint_patient(), routes!(patient_photo_slot))
        .routes(policy::complaint_patient(), routes!(patient_photo_url))
}

pub(super) fn staff_router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::complaint_staff(), routes!(staff_queue))
        .routes(policy::complaint_staff(), routes!(staff_detail))
        .routes(policy::complaint_staff(), routes!(staff_change_status))
        .routes(policy::complaint_staff(), routes!(staff_reply))
        .routes(policy::complaint_staff(), routes!(staff_forward))
        .routes(policy::complaint_staff(), routes!(staff_partner_response))
        .routes(policy::complaint_staff(), routes!(staff_photo_url))
}

fn fail(state: &AppState, cid: CorrelationId, e: ContentError) -> Response {
    // Hanya nama bagian: tanpa teks pesan, ID pasien, atau nomor tiket di log.
    if let ContentError::Internal(what) = &e {
        tracing::error!(error = *what, "complaint_request_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn ok<T: serde::Serialize>(cid: CorrelationId, d: T) -> Response {
    no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response())
}

fn created<T: serde::Serialize>(cid: CorrelationId, d: T) -> Response {
    no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response())
}

fn dto_error<E>(_: E) -> ContentError {
    ContentError::Internal("complaint_dto")
}

/// Dependensi use case; tanpa pemasangan `AppState::with_complaints` endpoint tiket `503` (bukan tanpa enkripsi).
fn ctx(state: &AppState) -> Result<Ctx<'_>, ContentError> {
    let c = state.complaints().ok_or(ContentError::Unavailable)?;
    Ok(Ctx {
        pool: state.pool(),
        clock: state.clock(),
        keyring: c.keyring.as_ref(),
        files: state.files(),
        valkey: &c.valkey,
        limits: c.limits,
        partner_forwarding: c.partner_forwarding,
    })
}

/// ID tiket di path yang bukan UUID = tidak ada (404, sama dengan milik orang lain, KU-03).
fn ticket_id(raw: &str) -> Result<Uuid, ContentError> {
    Uuid::parse_str(raw).map_err(|_| ContentError::NotFound)
}

const PATIENT_PHOTO_SLOT_ROUTE: &str = "/patient/v1/complaint-photo-upload-slots";
const PATIENT_PHOTO_URL_ROUTE: &str =
    "/patient/v1/complaints/{ticket_id}/photos/{photo_id}/download-url";
const STAFF_PHOTO_URL_ROUTE: &str =
    "/backoffice/v1/complaints/{ticket_id}/photos/{photo_id}/download-url";

fn body_error(e: &JsonRejection) -> ContentError {
    match e {
        e if crate::http_support::json_body_too_large(e) => ContentError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => ContentError::UnsupportedMediaType,
        // Teks galat serde tidak diteruskan (dapat memuat potongan teks pesan).
        JsonRejection::JsonDataError(_) => ContentError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => ContentError::BadRequest,
    }
}

fn query_error() -> ContentError {
    ContentError::Validation(vec![FieldError::new(
        "$query",
        "invalid_format",
        "Parameter tidak valid",
    )])
}

fn cursor(raw: Option<&str>) -> Result<Option<Uuid>, ContentError> {
    raw.map(Uuid::parse_str).transpose().map_err(|_| {
        ContentError::Validation(vec![FieldError::new(
            "cursor",
            "invalid_format",
            "Cursor tidak valid",
        )])
    })
}

fn list_response(
    cid: CorrelationId,
    r: Result<(Vec<svc::TicketSummary>, Meta), ContentError>,
) -> Result<Response, ContentError> {
    let (items, meta) = r?;
    let data = items
        .into_iter()
        .map(TicketSummaryDto::from_view)
        .collect::<Result<Vec<_>, _>>()
        .map_err(dto_error)?;
    Ok(no_store(
        ApiSuccess(Success::page(data, meta).with_correlation_id(cid)).into_response(),
    ))
}

macro_rules! tri {
    ($state:expr, $cid:expr, $e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return fail($state, $cid, e),
        }
    };
}

// ----- pasien -----

/// ID pesanan terkait dari isian: kosong = tanpa pesanan terkait; bukan UUID = `422` pada field itu.
fn patient_order_id(raw: Option<&str>) -> Result<Option<Uuid>, ContentError> {
    raw.map(|r| {
        Uuid::parse_str(r).map_err(|_| {
            ContentError::Validation(vec![FieldError::new(
                "patient_order_id",
                "invalid_format",
                "ID pesanan tidak valid",
            )])
        })
    })
    .transpose()
}

/// Mengajukan tiket keluhan (US-1103 AC1). Tiket berstatus "Baru" dan nomor tiket dikembalikan. Hanya untuk akun
/// pemanggil sendiri. Klaim refund (US-807) dan permintaan hak subjek data (US-1602) memakai alurnya sendiri.
#[utoipa::path(
    post,
    path = "/patient/v1/complaints",
    tag = "complaint",
    operation_id = "complaint_create",
    security(("bearer" = [])),
    request_body(content = CreateComplaintRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Tiket dibuat; status Baru.", body = TicketCreatedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789), atau foto melebihi 5 MiB.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun belum memiliki data pasien, pesanan terkait tidak ada atau milik akun lain, atau slot foto tidak ada, milik akun lain, kedaluwarsa, atau sudah dipakai (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON, atau isi foto bukan JPG/PNG yang sah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Kategori atau deskripsi tidak valid (deskripsi 1-2000 karakter), ID pesanan terkait bukan UUID, ID slot foto tidak valid/berulang/lebih dari 3, atau foto belum diunggah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas penggunaan tercapai (1006): tiket per hari, balasan per hari, tiket terbuka, atau pesan per tiket (nilai sementara, KEPUTUSAN-568).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn patient_create(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<CreateComplaintRequest>, JsonRejection>,
) -> Response {
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let slots = tri!(
        &state,
        cid,
        photos::parse_photo_slots(&req.photo_upload_slot_ids)
    );
    let order = tri!(
        &state,
        cid,
        patient_order_id(req.patient_order_id.as_deref())
    );
    let c = tri!(&state, cid, ctx(&state));
    let v = tri!(
        &state,
        cid,
        svc::create_ticket(&c, &principal, req.category, &req.body, order, &slots).await
    );
    let dto = tri!(
        &state,
        cid,
        TicketCreatedDto::from_view(v).map_err(dto_error)
    );
    created(cid, dto)
}

/// Tiket milik pemanggil, terbaru lebih dulu.
#[utoipa::path(
    get,
    path = "/patient/v1/complaints",
    tag = "complaint",
    operation_id = "complaint_list",
    security(("bearer" = [])),
    params(PageParams),
    responses(
        (status = 200, description = "Daftar tiket milik pemanggil.", body = TicketListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn patient_list(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<PageParams>, QueryRejection>,
) -> Response {
    let Query(p) = tri!(&state, cid, params.map_err(|_| query_error()));
    let after = tri!(&state, cid, cursor(p.cursor.as_deref()));
    let c = tri!(&state, cid, ctx(&state));
    let r = svc::list_own(&c, &principal, after, p.limit).await;
    tri!(&state, cid, list_response(cid, r))
}

/// Detail tiket milik pemanggil beserta percakapannya (US-1103 AC2). Tiket milik pasien lain dijawab 404.
#[utoipa::path(
    get,
    path = "/patient/v1/complaints/{ticket_id}",
    tag = "complaint",
    operation_id = "complaint_get",
    security(("bearer" = [])),
    params(("ticket_id" = String, Path, description = "ID tiket (UUID).")),
    responses(
        (status = 200, description = "Detail tiket.", body = PatientTicketEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Tiket tidak ada atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn patient_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let id = tri!(&state, cid, ticket_id(&raw));
    let c = tri!(&state, cid, ctx(&state));
    let v = tri!(&state, cid, svc::own_ticket(&c, &principal, id).await);
    let dto = tri!(
        &state,
        cid,
        PatientTicketDto::from_view(v).map_err(dto_error)
    );
    ok(cid, dto)
}

/// Pasien membalas tiketnya (US-1103 AC2), dengan lampiran foto opsional (US-1103 AC1). Tiket "Menunggu pasien"
/// kembali "Diproses". Tiket "Selesai" dibuka kembali bila balasan datang dalam 7 hari sejak penutupan (US-1104 AC3);
/// lewat dari itu `3701`.
#[utoipa::path(
    post,
    path = "/patient/v1/complaints/{ticket_id}/replies",
    tag = "complaint",
    operation_id = "complaint_reply",
    security(("bearer" = [])),
    params(("ticket_id" = String, Path, description = "ID tiket (UUID).")),
    request_body(content = ComplaintPatientReplyRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Balasan tersimpan.", body = ReplyEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789), atau foto melebihi 5 MiB.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Tiket tidak ada atau bukan milik akun ini, atau slot foto tidak ada, milik akun lain, kedaluwarsa, atau sudah dipakai (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3701: tiket sudah selesai lebih dari 7 hari; ajukan tiket baru (US-1104 AC3). 3005: status berubah bersamaan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON, atau isi foto bukan JPG/PNG yang sah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Teks kosong atau lebih dari 2000 karakter, ID slot foto tidak valid/berulang/lebih dari 3, atau foto belum diunggah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas penggunaan tercapai (1006): tiket per hari, balasan per hari, tiket terbuka, atau pesan per tiket (nilai sementara, KEPUTUSAN-568).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn patient_reply(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<ComplaintPatientReplyRequest>, JsonRejection>,
) -> Response {
    let id = tri!(&state, cid, ticket_id(&raw));
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let slots = tri!(
        &state,
        cid,
        photos::parse_photo_slots(&req.photo_upload_slot_ids)
    );
    let c = tri!(&state, cid, ctx(&state));
    let v = tri!(
        &state,
        cid,
        svc::patient_reply(&c, &principal, id, &req.body, &slots).await
    );
    created(cid, ReplyDto::from_view(v))
}

/// Slot unggah foto lampiran keluhan (US-1103 AC1; ADR-018): URL bertanda tangan berumur pendek ke object storage.
/// Foto baru terlampir setelah ID slot disebut di pengajuan tiket atau balasan (isi diperiksa: JPG/PNG, metadata
/// dibuang).
#[utoipa::path(
    post,
    path = "/patient/v1/complaint-photo-upload-slots",
    tag = "complaint",
    operation_id = "complaint_photo_upload_slot",
    security(("bearer" = [])),
    request_body(content = ComplaintPhotoSlotRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Slot unggah diterbitkan.", body = ComplaintPhotoSlotEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun belum memiliki data pasien.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Ukuran melebihi 5 MiB, atau badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Jenis bukan image/jpeg atau image/png, atau badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas slot unggah foto per jam tercapai (1006).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn patient_photo_slot(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<ComplaintPhotoSlotRequest>, JsonRejection>,
) -> Response {
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let c = tri!(&state, cid, ctx(&state));
    let t = tri!(
        &state,
        cid,
        photos::create_photo_slot(
            &c,
            &principal,
            PATIENT_PHOTO_SLOT_ROUTE,
            req.content_type,
            req.size_bytes
        )
        .await
    );
    let dto = tri!(
        &state,
        cid,
        ComplaintPhotoSlotDto::from_ticket(t).map_err(dto_error)
    );
    created(cid, dto)
}

/// URL unduh berumur pendek untuk satu foto lampiran di tiket milik pemanggil (ADR-018 butir 3). Tiket pasien lain
/// atau foto yang bukan milik tiket itu dijawab 404 yang sama (KU-03).
#[utoipa::path(
    post,
    path = "/patient/v1/complaints/{ticket_id}/photos/{photo_id}/download-url",
    tag = "complaint",
    operation_id = "complaint_photo_download_url",
    security(("bearer" = [])),
    params(
        ("ticket_id" = String, Path, description = "ID tiket (UUID)."),
        ("photo_id" = String, Path, description = "ID foto lampiran (UUID) dari `photo_ids` pesan.")
    ),
    responses(
        (status = 200, description = "URL unduh diterbitkan.", body = ComplaintPhotoUrlEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Tiket atau foto tidak ada atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn patient_photo_url(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path((raw_ticket, raw_photo)): Path<(String, String)>,
) -> Response {
    let id = tri!(&state, cid, ticket_id(&raw_ticket));
    let photo = tri!(&state, cid, ticket_id(&raw_photo));
    let c = tri!(&state, cid, ctx(&state));
    let t = tri!(
        &state,
        cid,
        photos::patient_photo_url(&c, &principal, PATIENT_PHOTO_URL_ROUTE, id, photo).await
    );
    let dto = tri!(
        &state,
        cid,
        ComplaintPhotoUrlDto::from_ticket(t).map_err(dto_error)
    );
    ok(cid, dto)
}

// ----- Layanan Pelanggan -----

/// URL unduh berumur pendek untuk satu foto lampiran tiket (US-1104). Akses dicatat E-05 dengan subjek pemilik tiket
/// dan di-commit sebelum URL diterbitkan (ADR-018 butir 3, PRD §7.1).
#[utoipa::path(
    post,
    path = "/backoffice/v1/complaints/{ticket_id}/photos/{photo_id}/download-url",
    tag = "complaint",
    operation_id = "complaint_staff_photo_download_url",
    security(("bearer" = [])),
    params(
        ("ticket_id" = String, Path, description = "ID tiket (UUID)."),
        ("photo_id" = String, Path, description = "ID foto lampiran (UUID) dari `photo_ids` pesan.")
    ),
    responses(
        (status = 200, description = "URL unduh diterbitkan.", body = ComplaintPhotoUrlEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Tiket atau foto tidak ada, atau foto bukan milik tiket itu.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn staff_photo_url(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path((raw_ticket, raw_photo)): Path<(String, String)>,
) -> Response {
    let id = tri!(&state, cid, ticket_id(&raw_ticket));
    let photo = tri!(&state, cid, ticket_id(&raw_photo));
    let c = tri!(&state, cid, ctx(&state));
    let t = tri!(
        &state,
        cid,
        photos::staff_photo_url(&c, &principal, STAFF_PHOTO_URL_ROUTE, id, photo).await
    );
    let dto = tri!(
        &state,
        cid,
        ComplaintPhotoUrlDto::from_ticket(t).map_err(dto_error)
    );
    ok(cid, dto)
}

/// Antrean tiket keluhan, terlama lebih dulu (US-1104 AC1). Tanpa filter = semua yang belum Selesai.
#[utoipa::path(
    get,
    path = "/backoffice/v1/complaints",
    tag = "complaint",
    operation_id = "complaint_queue",
    security(("bearer" = [])),
    params(QueueParams),
    responses(
        (status = 200, description = "Antrean tiket.", body = TicketListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn staff_queue(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<QueueParams>, QueryRejection>,
) -> Response {
    let Query(p) = tri!(&state, cid, params.map_err(|_| query_error()));
    let c = tri!(&state, cid, ctx(&state));
    let r = svc::queue(
        &c,
        &principal,
        p.status.map(Into::into),
        p.cursor.as_deref(),
        p.limit,
    )
    .await;
    tri!(&state, cid, list_response(cid, r))
}

/// Detail tiket untuk Layanan Pelanggan: percakapan, penerusan, dan riwayat status.
#[utoipa::path(
    get,
    path = "/backoffice/v1/complaints/{ticket_id}",
    tag = "complaint",
    operation_id = "complaint_staff_get",
    security(("bearer" = [])),
    params(("ticket_id" = String, Path, description = "ID tiket (UUID).")),
    responses(
        (status = 200, description = "Detail tiket.", body = StaffTicketEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Tiket tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn staff_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let id = tri!(&state, cid, ticket_id(&raw));
    let c = tri!(&state, cid, ctx(&state));
    let v = tri!(&state, cid, svc::staff_ticket(&c, &principal, id).await);
    let dto = tri!(&state, cid, StaffTicketDto::from_view(v).map_err(dto_error));
    ok(cid, dto)
}

/// Mengubah status tiket: Diproses, Menunggu pasien, atau Selesai (US-1104 AC1). Transisi tidak sah (ke status
/// yang sama, ke Baru, atau membuka tiket Selesai) dijawab 409; tiket Selesai dibuka kembali hanya oleh balasan pasien.
#[utoipa::path(
    post,
    path = "/backoffice/v1/complaints/{ticket_id}/status",
    tag = "complaint",
    operation_id = "complaint_status_change",
    security(("bearer" = [])),
    params(("ticket_id" = String, Path, description = "ID tiket (UUID).")),
    request_body(content = ChangeStatusRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Status berubah.", body = StatusChangedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Tiket tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "Transisi status tidak sah dari status saat ini (3005).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Status tujuan tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn staff_change_status(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<ChangeStatusRequest>, JsonRejection>,
) -> Response {
    let id = tri!(&state, cid, ticket_id(&raw));
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let c = tri!(&state, cid, ctx(&state));
    let to = tri!(
        &state,
        cid,
        svc::change_status(&c, &principal, id, req.to_status.into()).await
    );
    ok(
        cid,
        StatusChangedDto {
            ticket_id: id.hyphenated().to_string(),
            status: to.into(),
        },
    )
}

/// Balasan Layanan Pelanggan ke pasien (tidak terlihat rekanan). Tiket Selesai tidak menerima balasan.
#[utoipa::path(
    post,
    path = "/backoffice/v1/complaints/{ticket_id}/replies",
    tag = "complaint",
    operation_id = "complaint_staff_reply",
    security(("bearer" = [])),
    params(("ticket_id" = String, Path, description = "ID tiket (UUID).")),
    request_body(content = BodyRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Balasan tersimpan.", body = MessageCreatedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Tiket tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "Tiket sudah Selesai (3005).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Teks kosong atau lebih dari 2000 karakter.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas penggunaan tercapai (1006): tiket per hari, balasan per hari, tiket terbuka, atau pesan per tiket (nilai sementara, KEPUTUSAN-568).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn staff_reply(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<BodyRequest>, JsonRejection>,
) -> Response {
    let id = tri!(&state, cid, ticket_id(&raw));
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let c = tri!(&state, cid, ctx(&state));
    let m = tri!(
        &state,
        cid,
        svc::staff_reply(&c, &principal, id, &req.body).await
    );
    created(
        cid,
        MessageCreatedDto {
            message_id: m.hyphenated().to_string(),
        },
    )
}

/// Meneruskan tiket ke rekanan (US-1104 AC2): menulis penanda penerusan dan satu catatan untuk rekanan. Pesan
/// pasien tidak pernah ikut diteruskan (tanpa data klinis, KEPUTUSAN-53). Halaman portal rekanan (US-1203) di luar
/// cakupan rilis ini; penanda ini yang kelak dibaca portal.
#[utoipa::path(
    post,
    path = "/backoffice/v1/complaints/{ticket_id}/forwards",
    tag = "complaint",
    operation_id = "complaint_forward",
    security(("bearer" = [])),
    params(("ticket_id" = String, Path, description = "ID tiket (UUID).")),
    request_body(content = ForwardRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Tiket diteruskan.", body = MessageCreatedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Layanan Pelanggan, atau penerusan ke rekanan belum diaktifkan di konfigurasi (3702, bawaan mati; KEPUTUSAN-567).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Tiket tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "Tiket sudah Selesai atau sudah diteruskan ke rekanan itu (3005).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "ID rekanan bukan UUID, atau catatan kosong atau lebih dari 2000 karakter.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas penggunaan tercapai (1006): tiket per hari, balasan per hari, tiket terbuka, atau pesan per tiket (nilai sementara, KEPUTUSAN-568).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn staff_forward(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<ForwardRequest>, JsonRejection>,
) -> Response {
    let id = tri!(&state, cid, ticket_id(&raw));
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let partner = tri!(
        &state,
        cid,
        Uuid::parse_str(&req.partner_id).map_err(|_| ContentError::Validation(vec![
            FieldError::new("partner_id", "invalid_format", "ID rekanan tidak valid")
        ]))
    );
    let c = tri!(&state, cid, ctx(&state));
    let m = tri!(
        &state,
        cid,
        svc::forward_to_partner(&c, &principal, id, partner, &req.partner_note).await
    );
    created(
        cid,
        MessageCreatedDto {
            message_id: m.hyphenated().to_string(),
        },
    )
}

/// Mencatat tanggapan rekanan yang diterima di luar portal (US-1104 AC2). Hanya untuk tiket yang sudah diteruskan.
#[utoipa::path(
    post,
    path = "/backoffice/v1/complaints/{ticket_id}/partner-responses",
    tag = "complaint",
    operation_id = "complaint_partner_response_record",
    security(("bearer" = [])),
    params(("ticket_id" = String, Path, description = "ID tiket (UUID).")),
    request_body(content = BodyRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Tanggapan rekanan tercatat.", body = MessageCreatedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Tiket tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "Tiket sudah Selesai (3005).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Tiket belum diteruskan ke rekanan (galat isian ticket), atau teks kosong atau lebih dari 2000 karakter.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas penggunaan tercapai (1006): tiket per hari, balasan per hari, tiket terbuka, atau pesan per tiket (nilai sementara, KEPUTUSAN-568).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn staff_partner_response(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<BodyRequest>, JsonRejection>,
) -> Response {
    let id = tri!(&state, cid, ticket_id(&raw));
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let c = tri!(&state, cid, ctx(&state));
    let m = tri!(
        &state,
        cid,
        svc::record_partner_response(&c, &principal, id, &req.body).await
    );
    created(
        cid,
        MessageCreatedDto {
            message_id: m.hyphenated().to_string(),
        },
    )
}
