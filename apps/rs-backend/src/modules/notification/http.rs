//! Handler kotak notifikasi pasien (`/patient/v1/notifications`, US-1001 AC4). Rute berkebijakan (`policy.rs`);
//! token, status akun, dan sesi ditegakkan middleware crate `authz` sebelum handler. Handler hanya mengurai parameter,
//! memanggil satu fungsi use case, dan memetakan hasil ke envelope ADR-034. Respons tidak boleh disimpan cache.

use super::error::InboxError;
use super::inbox::{self as svc, InboxItem};
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::own_inbox(), routes!(inbox_list))
        .routes(policy::own_inbox(), routes!(inbox_unread_count))
        .routes(policy::own_inbox(), routes!(inbox_mark_read))
        .routes(policy::own_inbox(), routes!(inbox_mark_all_read))
}

/// Halaman kotak notifikasi.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct PageParams {
    /// Cursor dari `data.next_cursor` halaman sebelumnya (UUID).
    #[param(
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    limit: Option<i64>,
}

/// Satu notifikasi di kotak notifikasi. Tanpa teks jadi: aplikasi menampilkan judul dan isi dari `template_code`
/// (KEPUTUSAN-42). Isi tidak pernah memuat diagnosis, nama obat, nilai hasil lab, atau isi chat (AB-73).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct NotificationDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    notification_id: String,
    /// Kejadian matriks EP-10: `identity_approved`, `identity_rejected`, `complaint_replied`,
    /// `data_subject_request_completed`, `data_subject_request_rejected`, `appointment_reminder`,
    /// `corporate_service_rescheduled`, `payment_succeeded` (pembayaran pesanan berhasil; tujuan `patient_order`, bukti
    /// pembayaran dibuka dari detail pesanan), `corporate_service_scheduled` (jadwal pertama layanan korporat
    /// ditetapkan; tujuan `corporate_service`), `registration_checked_in`, `registration_completed`,
    /// `registration_no_show` (pendaftaran klinik/lab menjadi Check-in, Selesai, atau Pasien tidak hadir; tujuan
    /// `patient_order`; untuk tidak hadir aplikasi menyampaikan pesanan ditutup tanpa refund), `lab_result_available`,
    /// `lab_result_corrected` (hasil lab tersedia atau dikoreksi lab; tujuan `lab_result`, dibuka lewat daftar hasil lab)
    /// (daftar bertambah).
    #[schema(example = "identity_approved")]
    event_type: String,
    /// Kode templat teks yang ditampilkan aplikasi.
    #[schema(example = "identity_approved")]
    template_code: String,
    /// Jenis tujuan saat diketuk: `identity_verification_request`, `complaint_ticket`, `data_subject_request`,
    /// `patient_order` (pesanan; untuk pendaftaran klinik/lab dibuka lewat detail pendaftaran), atau `corporate_service`
    /// (layanan korporat; ID = `corporate_order_id` di `GET /patient/v1/corporate-services`), atau `lab_result` (hasil
    /// lab; ID = `id` hasil di `GET /patient/v1/lab-results`) (daftar bertambah);
    /// `null` bila tanpa tujuan.
    #[schema(required, example = "identity_verification_request")]
    target_type: Option<String>,
    /// ID tujuan saat diketuk (pengajuan verifikasi, tiket keluhan, permintaan hak subjek data, atau pesanan); `null`
    /// bila tanpa tujuan.
    #[schema(required, example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    target_id: Option<String>,
    /// Waktu kejadian (jam server).
    #[schema(format = DateTime, example = "2027-03-01T03:00:00Z")]
    created_at: String,
    /// Sudah dibaca (tanda "Baru"/"Dibaca").
    is_read: bool,
    /// Waktu pertama ditandai dibaca; `null` bila belum.
    #[schema(required, format = DateTime, example = json!(null))]
    read_at: Option<String>,
}

fn ts(t: OffsetDateTime) -> Result<String, InboxError> {
    t.format(&Rfc3339)
        .map_err(|_| InboxError::Internal("notification_timestamp_format"))
}

impl NotificationDto {
    fn from_item(v: InboxItem) -> Result<Self, InboxError> {
        Ok(Self {
            notification_id: v.id.hyphenated().to_string(),
            event_type: v.event_type,
            template_code: v.template_code,
            target_type: v.target_type,
            target_id: v.target_id.map(|id| id.hyphenated().to_string()),
            created_at: ts(v.created_at)?,
            is_read: v.read_at.is_some(),
            read_at: v.read_at.map(ts).transpose()?,
        })
    }
}

/// Jumlah notifikasi belum dibaca.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct UnreadCountDto {
    #[schema(example = 2)]
    unread_count: i64,
}

/// Notifikasi yang ditandai dibaca.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct MarkedReadDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    notification_id: String,
    /// Waktu pertama ditandai dibaca (penandaan ulang mengembalikan waktu yang sama).
    #[schema(format = DateTime, example = "2027-03-01T03:05:00Z")]
    read_at: String,
}

/// Hasil tandai semua dibaca.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct MarkedAllReadDto {
    /// Jumlah notifikasi yang baru ditandai dibaca oleh permintaan ini.
    #[schema(example = 2)]
    marked_count: u64,
    /// Masih ada notifikasi belum dibaca (lebih dari 1000 per permintaan); kirim ulang permintaan.
    has_more: bool,
}

envelope_schema!(
    /// Halaman kotak notifikasi (ADR-034 butir 3).
    NotificationListEnvelope {
        page: NotificationDto,
        NotificationListData
    }
);
envelope_schema!(
    /// Jumlah notifikasi belum dibaca.
    UnreadCountEnvelope {
        data: UnreadCountDto
    }
);
envelope_schema!(
    /// Notifikasi yang ditandai dibaca.
    MarkedReadEnvelope {
        data: MarkedReadDto
    }
);
envelope_schema!(
    /// Hasil tandai semua dibaca.
    MarkedAllReadEnvelope {
        data: MarkedAllReadDto
    }
);

fn fail(state: &AppState, cid: CorrelationId, e: InboxError) -> Response {
    // Hanya nama bagian: tanpa ID akun atau notifikasi di log.
    if let InboxError::Internal(what) = &e {
        tracing::error!(error = *what, "notification_inbox_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn ok<T: Serialize>(cid: CorrelationId, d: T) -> Response {
    no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response())
}

macro_rules! tri {
    ($state:expr, $cid:expr, $e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return fail($state, $cid, e),
        }
    };
}

fn query_error() -> InboxError {
    InboxError::Validation(vec![FieldError::new(
        "$query",
        "invalid_format",
        "Parameter tidak valid",
    )])
}

fn cursor(raw: Option<&str>) -> Result<Option<Uuid>, InboxError> {
    raw.map(Uuid::parse_str).transpose().map_err(|_| {
        InboxError::Validation(vec![FieldError::new(
            "cursor",
            "invalid_format",
            "Cursor tidak valid",
        )])
    })
}

/// Kotak notifikasi akun pemanggil, terbaru lebih dulu, dengan tanda dibaca (US-1001 AC4, CR-007).
#[utoipa::path(
    get,
    path = "/patient/v1/notifications",
    tag = "notification",
    operation_id = "notification_list",
    security(("bearer" = [])),
    params(PageParams),
    responses(
        (status = 200, description = "Halaman kotak notifikasi milik pemanggil.", body = NotificationListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau bukan realm pasien, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn inbox_list(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<PageParams>, QueryRejection>,
) -> Response {
    let Query(p) = tri!(&state, cid, params.map_err(|_| query_error()));
    let after = tri!(&state, cid, cursor(p.cursor.as_deref()));
    let (items, meta) = tri!(
        &state,
        cid,
        svc::list(state.pool(), &principal, after, p.limit).await
    );
    let data = tri!(
        &state,
        cid,
        items
            .into_iter()
            .map(NotificationDto::from_item)
            .collect::<Result<Vec<_>, _>>()
    );
    no_store(ApiSuccess(Success::page(data, meta).with_correlation_id(cid)).into_response())
}

/// Jumlah notifikasi akun pemanggil yang belum dibaca (penanda di beranda).
#[utoipa::path(
    get,
    path = "/patient/v1/notifications/unread-count",
    tag = "notification",
    operation_id = "notification_unread_count",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Jumlah belum dibaca.", body = UnreadCountEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau bukan realm pasien, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn inbox_unread_count(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let n = tri!(
        &state,
        cid,
        svc::unread_count(state.pool(), &principal).await
    );
    ok(cid, UnreadCountDto { unread_count: n })
}

/// Menandai satu notifikasi milik pemanggil sudah dibaca. Idempoten. Notifikasi milik akun lain dijawab 404.
#[utoipa::path(
    post,
    path = "/patient/v1/notifications/{notification_id}/read",
    tag = "notification",
    operation_id = "notification_mark_read",
    security(("bearer" = [])),
    params(("notification_id" = String, Path, description = "ID notifikasi (UUID).")),
    responses(
        (status = 200, description = "Ditandai dibaca (atau sudah sebelumnya).", body = MarkedReadEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau bukan realm pasien, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Notifikasi tidak ada atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn inbox_mark_read(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    // ID bukan UUID = tidak ada (404, sama dengan milik akun lain, KU-03).
    let id = tri!(
        &state,
        cid,
        Uuid::parse_str(&raw).map_err(|_| InboxError::NotFound)
    );
    let read_at = tri!(
        &state,
        cid,
        svc::mark_read(state.pool(), state.clock(), &principal, id).await
    );
    let read_at = tri!(&state, cid, ts(read_at));
    ok(
        cid,
        MarkedReadDto {
            notification_id: id.hyphenated().to_string(),
            read_at,
        },
    )
}

/// Menandai semua notifikasi pemanggil yang belum dibaca sudah dibaca (tombol "Tandai dibaca", wireframe A02).
#[utoipa::path(
    post,
    path = "/patient/v1/notifications/read-all",
    tag = "notification",
    operation_id = "notification_mark_all_read",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Notifikasi belum dibaca ditandai dibaca.", body = MarkedAllReadEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau bukan realm pasien, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn inbox_mark_all_read(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = tri!(
        &state,
        cid,
        svc::mark_all_read(state.pool(), state.clock(), &principal).await
    );
    ok(
        cid,
        MarkedAllReadDto {
            marked_count: r.marked_count,
            has_more: r.has_more,
        },
    )
}
