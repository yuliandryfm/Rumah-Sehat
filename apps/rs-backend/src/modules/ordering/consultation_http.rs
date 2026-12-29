//! Handler pemesanan sesi konsultasi pasien (`/patient/v1/consultation-bookings`, US-304 AC1/AC3; ADR-038 butir 12).
//! Token, status akun, dan sesi ditegakkan middleware `authz`; handler memeriksa sakelar dan batas laju lebih dulu
//! ([`svc::admit`]), lalu mengurai DTO dan memanggil satu fungsi service. Respons tidak disimpan cache. Keluhan awal
//! tidak pernah dikembalikan (hanya `has_chief_complaint`) dan tidak digemakan di galat `1001`.
//! Riwayat konsultasi pasien (`GET`, US-310 AC1/AC3) memakai [`history`]. Pembatalan sesudah bayar (TD-1604, US-805)
//! memakai [`cancel_paid_svc`] dengan isian dan bentuk syarat yang sama dengan pendaftaran klinik/lab.
//! Membuka ruang sesi (US-305 AC1, US-306 AC1, bagian pasien) memakai [`room`].

use super::consultation_cancel as cancel_svc;
use super::consultation_cancel_paid as cancel_paid_svc;
use super::consultation_domain::{self as cdomain, ConsultationRequest, ConsultationStatus};
use super::consultation_history::{self as history, HistoryItem, HistoryQuery};
use super::consultation_room::{self as room, RoomView};
use super::consultation_service::{self as svc, ConsultationCtx, ConsultationView};
use super::domain;
use super::dto::{
    CancelPaidRequest, CancellationTermsDto, CancellationTermsEnvelope, RegistrationRefundDto,
};
use super::error::OrderingError;
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::practitioner::api::Profession;
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Json, Path, Query, State};
use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::routes;

/// Header kunci idempotensi dari aplikasi (KU-05).
const IDEMPOTENCY_KEY_HEADER: &str = "idempotency-key";

pub(super) fn patient_router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::patient(), routes!(create_booking, list_bookings))
        .routes(policy::patient(), routes!(booking_detail))
        .routes(policy::patient(), routes!(booking_cancel))
        .routes(policy::patient(), routes!(booking_cancellation_terms))
        .routes(policy::patient(), routes!(booking_cancel_paid))
        .routes(policy::patient(), routes!(room_entry))
}

fn ctx(state: &AppState) -> ConsultationCtx<'_> {
    ConsultationCtx {
        pool: state.pool(),
        clock: state.clock(),
        shared_clock: state.shared_clock(),
        drafts: state.consent_draft_policy(),
        booking: state.consultation_booking(),
    }
}

fn fail(state: &AppState, cid: CorrelationId, e: OrderingError) -> Response {
    // Hanya nama bagian: tanpa ID penerima layanan, harga, keluhan, atau isi permintaan di log.
    if let OrderingError::Internal(what) = &e {
        tracing::error!(error = *what, "consultation_booking_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

macro_rules! tri {
    ($state:expr, $cid:expr, $e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return fail($state, $cid, e),
        }
    };
}

fn body_error(e: &JsonRejection) -> OrderingError {
    match e {
        e if crate::http_support::json_body_too_large(e) => OrderingError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => OrderingError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => OrderingError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => OrderingError::BadRequest,
    }
}

/// Tepat satu header `Idempotency-Key` berisi UUID; selain itu `1003`.
fn idempotency_key(headers: &HeaderMap) -> Result<Uuid, OrderingError> {
    let mut values = headers.get_all(IDEMPOTENCY_KEY_HEADER).iter();
    let (Some(v), None) = (values.next(), values.next()) else {
        return Err(OrderingError::BadRequest);
    };
    v.to_str()
        .ok()
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or(OrderingError::BadRequest)
}

/// Isian pemesanan sesi konsultasi. `Debug` tanpa keluhan.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateConsultationBookingRequest {
    /// Tenaga kesehatan (UUID dari pencarian US-303).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    health_worker_id: String,
    /// Slot jadwal tenaga kesehatan itu (UUID).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    consultation_slot_id: String,
    /// `chat` atau `video`; harus sama dengan jenis slot.
    #[schema(example = "chat")]
    consultation_mode: String,
    /// Penerima layanan milik akun pemanggil yang identitasnya sudah "Disetujui" (US-107).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d")]
    care_recipient_id: String,
    /// Keluhan awal (opsional, paling banyak 500 karakter, US-304 AC1). Hanya dapat dibaca tenaga kesehatan sesi dan
    /// pasien sesudah pesanan dibayar; tidak pernah dikembalikan endpoint ini.
    #[schema(max_length = 500, example = "Batuk dan demam sejak dua hari")]
    #[serde(default)]
    chief_complaint: Option<String>,
    /// Harga bayar yang ditampilkan ke pasien (Rupiah, tanpa PPN). Berbeda dari harga saat ini = `3209`.
    #[schema(minimum = 0, maximum = 999_999_999_999_i64, example = 110000)]
    quoted_price_idr: i64,
}

impl std::fmt::Debug for CreateConsultationBookingRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreateConsultationBookingRequest")
            .finish_non_exhaustive()
    }
}

fn uuid_field(raw: &str, field: &str, message: &str) -> Result<Uuid, FieldError> {
    Uuid::parse_str(raw).map_err(|_| FieldError::new(field, "invalid_format", message))
}

fn parse_request(
    req: &CreateConsultationBookingRequest,
) -> Result<ConsultationRequest, OrderingError> {
    let hw = uuid_field(
        &req.health_worker_id,
        "health_worker_id",
        "ID tenaga kesehatan tidak valid",
    );
    let slot = uuid_field(
        &req.consultation_slot_id,
        "consultation_slot_id",
        "ID jadwal tidak valid",
    );
    let cr = uuid_field(
        &req.care_recipient_id,
        "care_recipient_id",
        "ID penerima layanan tidak valid",
    );
    let rest = cdomain::validate(
        &req.consultation_mode,
        req.chief_complaint.as_deref(),
        req.quoted_price_idr,
    );
    match (hw, slot, cr, rest) {
        (Ok(health_worker_id), Ok(consultation_slot_id), Ok(care_recipient_id), Ok((mode, c))) => {
            Ok(ConsultationRequest {
                health_worker_id,
                consultation_slot_id,
                mode,
                care_recipient_id,
                chief_complaint: c,
                quoted_price_idr: req.quoted_price_idr,
            })
        }
        (hw, slot, cr, rest) => {
            let mut errors: Vec<FieldError> = [hw.err(), slot.err(), cr.err()]
                .into_iter()
                .flatten()
                .collect();
            if let Err(more) = rest {
                errors.extend(more);
            }
            Err(OrderingError::Validation(errors))
        }
    }
}

/// Status pesanan konsultasi online (DD §0.9; label PRD §3.6 "Transisi bersama" dan "Konsultasi online"). Berbeda dari
/// status pendaftaran klinik/lab: ada `in_progress` dan `health_worker_no_show`, tanpa `checked_in` dan
/// `cancelled_by_system` (TD-1781).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ConsultationStatusDto {
    /// Menunggu pembayaran.
    AwaitingPayment,
    /// Terkonfirmasi.
    Confirmed,
    /// Kedaluwarsa.
    Expired,
    /// Dibatalkan pasien.
    CancelledByPatient,
    /// Dibatalkan rekanan (tenaga kesehatan, admin Ruang Sehat, atau sistem).
    CancelledByPartner,
    /// Berlangsung.
    InProgress,
    /// Tenaga kesehatan tidak hadir.
    HealthWorkerNoShow,
    /// Pasien tidak hadir.
    PatientNoShow,
    /// Selesai.
    Completed,
}

impl From<ConsultationStatus> for ConsultationStatusDto {
    fn from(s: ConsultationStatus) -> Self {
        match s {
            ConsultationStatus::AwaitingPayment => Self::AwaitingPayment,
            ConsultationStatus::Confirmed => Self::Confirmed,
            ConsultationStatus::Expired => Self::Expired,
            ConsultationStatus::CancelledByPatient => Self::CancelledByPatient,
            ConsultationStatus::CancelledByPartner => Self::CancelledByPartner,
            ConsultationStatus::InProgress => Self::InProgress,
            ConsultationStatus::HealthWorkerNoShow => Self::HealthWorkerNoShow,
            ConsultationStatus::PatientNoShow => Self::PatientNoShow,
            ConsultationStatus::Completed => Self::Completed,
        }
    }
}

impl From<ConsultationStatusDto> for ConsultationStatus {
    fn from(s: ConsultationStatusDto) -> Self {
        match s {
            ConsultationStatusDto::AwaitingPayment => Self::AwaitingPayment,
            ConsultationStatusDto::Confirmed => Self::Confirmed,
            ConsultationStatusDto::Expired => Self::Expired,
            ConsultationStatusDto::CancelledByPatient => Self::CancelledByPatient,
            ConsultationStatusDto::CancelledByPartner => Self::CancelledByPartner,
            ConsultationStatusDto::InProgress => Self::InProgress,
            ConsultationStatusDto::HealthWorkerNoShow => Self::HealthWorkerNoShow,
            ConsultationStatusDto::PatientNoShow => Self::PatientNoShow,
            ConsultationStatusDto::Completed => Self::Completed,
        }
    }
}

/// Pesanan sesi konsultasi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ConsultationBookingDto {
    /// ID pesanan (UUID).
    order_id: String,
    /// Nomor pesanan.
    order_number: String,
    /// Status pesanan.
    status: ConsultationStatusDto,
    /// Penerima layanan (UUID).
    care_recipient_id: Option<String>,
    /// Waktu pesanan dibuat (ISO 8601).
    created_at: String,
    /// Tenaga kesehatan (UUID).
    health_worker_id: String,
    /// Slot jadwal (UUID).
    consultation_slot_id: String,
    /// `chat` | `video`.
    consultation_mode: String,
    /// Mulai sesi (ISO 8601).
    scheduled_start_at: String,
    /// Akhir sesi (ISO 8601).
    scheduled_end_at: String,
    /// Durasi sesi (menit).
    duration_minutes: i32,
    /// Pasien menulis keluhan awal (isinya tidak dikembalikan, ADR-038 butir 5).
    has_chief_complaint: bool,
    /// Harga bayar satu sesi (Rupiah, tanpa PPN).
    unit_price_idr: i64,
    /// Batas bayar selama "Menunggu pembayaran"; slot ditahan sampai saat ini.
    payment_due_at: Option<String>,
    /// US-304 AC3: `true` bila pembatalan sesudah bayar tidak mendapat refund karena sesi mulai kurang dari PB-01 lagi.
    /// Hanya selama "Menunggu pembayaran".
    non_refundable_cancellation: Option<bool>,
    /// `true` = pasien dapat membatalkan pesanan yang sudah dibayar sekarang: status `confirmed` dan sesi belum mulai
    /// (US-805, TD-1604). Pembatalan lewat `GET .../cancellation-terms` (nominal refund) lalu `POST .../cancel-paid`.
    can_cancel_paid: bool,
    /// Refund terbaru pesanan ini (US-806, US-808); `null` bila tidak ada refund.
    #[schema(required)]
    refund: Option<RegistrationRefundDto>,
}

fn ts(t: OffsetDateTime) -> Result<String, OrderingError> {
    t.format(&Rfc3339)
        .map_err(|_| OrderingError::Internal("timestamp_format"))
}

impl ConsultationBookingDto {
    fn from_view(v: ConsultationView) -> Result<Self, OrderingError> {
        Ok(Self {
            order_id: v.order_id.to_string(),
            order_number: v.order_number,
            status: v.status.into(),
            care_recipient_id: v.care_recipient_id.map(|c| c.to_string()),
            created_at: ts(v.created_at)?,
            health_worker_id: v.health_worker_id.to_string(),
            consultation_slot_id: v.consultation_slot_id.to_string(),
            consultation_mode: v.consultation_mode,
            scheduled_start_at: ts(v.scheduled_start_at)?,
            scheduled_end_at: ts(v.scheduled_end_at)?,
            duration_minutes: v.duration_minutes,
            has_chief_complaint: v.has_chief_complaint,
            unit_price_idr: v.unit_price_idr,
            payment_due_at: v.payment_due_at.map(ts).transpose()?,
            non_refundable_cancellation: v.non_refundable_cancellation,
            can_cancel_paid: v.can_cancel_paid,
            refund: v
                .refund
                .map(|r| {
                    Ok::<_, OrderingError>(RegistrationRefundDto {
                        status: r.status.into(),
                        amount_idr: r.amount_idr,
                        created_at: ts(r.created_at)?,
                        updated_at: ts(r.updated_at)?,
                    })
                })
                .transpose()?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons pesanan sesi konsultasi.
    ConsultationBookingEnvelope {
        data: ConsultationBookingDto
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons pesanan sesi konsultasi baru.
    ConsultationBookingCreatedEnvelope {
        data: ConsultationBookingDto,
        created
    }
);

/// Memesan sesi konsultasi online (US-304 AC1, AC3). Slot ditahan sampai batas bayar (PB-07, tidak melewati batas
/// konfirmasi sesi), lalu pesanan berstatus "Menunggu pembayaran". Pembayaran dibuat terpisah lewat
/// `.../payment-attempts`. Kiriman ulang dengan `Idempotency-Key` dan isian yang sama mengembalikan pesanan yang sama
/// (`200`).
#[utoipa::path(
    post,
    path = "/patient/v1/consultation-bookings",
    tag = "consultation-booking",
    operation_id = "consultation_booking_create",
    security(("bearer" = [])),
    params(
        ("Idempotency-Key" = String, Header, description = "UUID per maksud memesan; dipakai ulang hanya untuk mengirim ulang isian yang sama (KU-05).")
    ),
    request_body(content = CreateConsultationBookingRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Pesanan dibuat; status awaiting_payment, slot ditahan sampai payment_due_at.", body = ConsultationBookingCreatedEnvelope, content_type = "application/json"),
        (status = 200, description = "Kiriman ulang dengan Idempotency-Key dan isian yang sama: pesanan yang sudah ada.", body = ConsultationBookingEnvelope, content_type = "application/json"),
        (status = 400, description = "1003: Idempotency-Key tidak ada atau bukan UUID, atau badan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: penerima layanan bukan milik akun ini atau tidak ada (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3006: Idempotency-Key sudah dipakai dengan isian berbeda. 3207: identitas penerima layanan belum disetujui (US-107). 3220/3221/3222: gerbang persetujuan. 3208: jadwal tidak tersedia (slot tidak ada, sudah dipesan atau ditahan, jenis berbeda, tenaga kesehatan tidak siap melayani, atau sisa waktu bayar kurang dari 5 menit). 3209: harga berubah. 3213: pemesanan konsultasi belum dibuka atau layanan belum dapat dipesan (harga tidak tersedia atau PPN profesi belum Bebas PPN). 3226: pesanan konsultasi yang menunggu pembayaran sudah mencapai batas.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: isian tidak valid (nilai keluhan tidak digemakan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "1006: terlalu banyak percobaan memesan, atau masa jeda sesudah beberapa pesanan tidak dibayar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: parameter waktu belum tersedia atau layanan tidak tersedia. Tidak ada pesanan.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn create_booking(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    headers: HeaderMap,
    body: Result<Json<CreateConsultationBookingRequest>, JsonRejection>,
) -> Response {
    let c = ctx(&state);
    // Sakelar lalu batas laju, sebelum badan dinilai (ADR-038 butir 3.3).
    tri!(&state, cid, svc::admit(&c, &principal).await);
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let key = tri!(&state, cid, idempotency_key(&headers));
    let req = tri!(&state, cid, parse_request(&req));
    let (view, created) = tri!(&state, cid, svc::create(&c, &principal, key, req).await);
    let dto = tri!(&state, cid, ConsultationBookingDto::from_view(view));
    let success = if created {
        Success::created(dto)
    } else {
        Success::ok(dto)
    };
    no_store(ApiSuccess(success.with_correlation_id(cid)).into_response())
}

/// Filter dan halaman riwayat konsultasi (US-310 AC1). Semua opsional; tanpa filter = semua sesi milik akun pemanggil,
/// termasuk untuk anggota keluarga yang sudah dihapus (AC3).
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct ConsultationHistoryParams {
    /// Hanya sesi untuk penerima layanan ini: pemilik akun atau anggota keluarganya, termasuk anggota keluarga yang
    /// sudah dihapus (US-310 AC3). Penerima layanan akun lain atau yang tidak ada = `3001`.
    #[param(
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    care_recipient_id: Option<String>,
    /// Hanya pesanan berstatus ini. Tanpa parameter ini, pesanan yang tidak jadi dibayar disembunyikan: `expired` dan
    /// `cancelled_by_patient` yang dibatalkan sebelum bayar (KEPUTUSAN-2810). Keduanya tetap dapat diminta lewat
    /// parameter ini; `cancelled_by_patient` lalu memuat pembatalan sebelum dan sesudah bayar.
    status: Option<ConsultationStatusDto>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (UUID).
    #[param(
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    limit: Option<i64>,
}

/// Jenis tenaga kesehatan di riwayat konsultasi (US-202 AC1).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ConsultationHistoryProfessionDto {
    /// Dokter.
    Doctor,
    /// Psikolog.
    Psychologist,
    /// Fisioterapis.
    Physiotherapist,
    /// Tenaga medis.
    MedicalStaff,
}

impl From<Profession> for ConsultationHistoryProfessionDto {
    fn from(p: Profession) -> Self {
        match p {
            Profession::Doctor => Self::Doctor,
            Profession::Psychologist => Self::Psychologist,
            Profession::Physiotherapist => Self::Physiotherapist,
            Profession::MedicalStaff => Self::MedicalStaff,
        }
    }
}

/// Tenaga kesehatan sesi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ConsultationHistoryHealthWorkerDto {
    /// Tenaga kesehatan (UUID).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    id: String,
    /// Nama tenaga kesehatan, juga bila profilnya sudah tidak aktif; `null` bila data tidak lagi tersedia.
    #[schema(required, example = "dr. Contoh Sintetis")]
    full_name: Option<String>,
    /// Jenis tenaga kesehatan; `null` bila tidak dikenal.
    #[schema(required)]
    profession: Option<ConsultationHistoryProfessionDto>,
}

/// Klinik penaung tenaga kesehatan sesi (BR-014).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ConsultationHistoryClinicDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2e")]
    id: String,
    /// Nama tampilan klinik.
    #[schema(example = "Klinik Rekanan Sehat")]
    display_name: String,
}

/// Satu sesi di riwayat konsultasi pasien (US-310 AC1). Tanpa keluhan, catatan, resep, atau chat (detail sesi selesai
/// menyusul bersama US-305, US-308, US-309).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ConsultationHistoryItemDto {
    /// ID pesanan konsultasi (UUID); detail lewat `GET /patient/v1/consultation-bookings/{order_id}`.
    order_id: String,
    /// Nomor pesanan.
    #[schema(example = "RS-270301-2HQ8WN")]
    order_number: String,
    /// Status pesanan.
    status: ConsultationStatusDto,
    /// Penerima layanan (UUID); tetap terisi walau anggota keluarga sudah dihapus dari akun (US-310 AC3).
    #[schema(required)]
    care_recipient_id: Option<String>,
    /// Nama penerima layanan, termasuk anggota keluarga yang sudah dihapus (US-310 AC3); `null` bila tidak lagi
    /// tersedia.
    #[schema(required, example = "Sari Contoh")]
    care_recipient_name: Option<String>,
    /// `chat` | `video`.
    #[schema(example = "chat")]
    consultation_mode: String,
    /// Mulai sesi (ISO 8601); tanggal riwayat.
    #[schema(format = DateTime)]
    scheduled_start_at: String,
    /// Akhir sesi (ISO 8601).
    #[schema(format = DateTime)]
    scheduled_end_at: String,
    /// Durasi sesi (menit).
    #[schema(example = 30)]
    duration_minutes: i32,
    health_worker: ConsultationHistoryHealthWorkerDto,
    /// Klinik penaung; `null` bila data klinik tidak lagi tersedia.
    #[schema(required)]
    clinic: Option<ConsultationHistoryClinicDto>,
    /// Harga bayar satu sesi (Rupiah, tanpa PPN).
    #[schema(example = 110000)]
    price_idr: i64,
    /// Waktu pesanan dibuat (ISO 8601).
    #[schema(format = DateTime)]
    created_at: String,
}

impl ConsultationHistoryItemDto {
    fn from_item(v: HistoryItem) -> Result<Self, OrderingError> {
        Ok(Self {
            order_id: v.order_id.hyphenated().to_string(),
            order_number: v.order_number,
            status: v.status.into(),
            care_recipient_id: v.care_recipient_id.map(|c| c.hyphenated().to_string()),
            care_recipient_name: v.care_recipient_name,
            consultation_mode: v.consultation_mode,
            scheduled_start_at: ts(v.scheduled_start_at)?,
            scheduled_end_at: ts(v.scheduled_end_at)?,
            duration_minutes: v.duration_minutes,
            health_worker: ConsultationHistoryHealthWorkerDto {
                id: v.health_worker.id.hyphenated().to_string(),
                full_name: v.health_worker.full_name,
                profession: v.health_worker.profession.map(Into::into),
            },
            clinic: v.clinic.map(|c| ConsultationHistoryClinicDto {
                id: c.id.hyphenated().to_string(),
                display_name: c.display_name,
            }),
            price_idr: v.unit_price_idr,
            created_at: ts(v.created_at)?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons riwayat konsultasi.
    ConsultationHistoryEnvelope {
        page: ConsultationHistoryItemDto,
        ConsultationHistoryData
    }
);

/// Riwayat konsultasi milik pemanggil, pesanan terbaru dulu (US-310 AC1, AC3): tanggal, tenaga kesehatan, jenis, dan
/// status per sesi, untuk pemilik akun dan anggota keluarganya (termasuk yang sudah dihapus). Daftar ringkas tanpa isi
/// klinis. Tanpa saringan `status`, pesanan yang tidak jadi dibayar (kedaluwarsa, dibatalkan sebelum bayar) tidak
/// ditampilkan (KEPUTUSAN-2810). Penerima layanan akun lain = `3001` dan percobaannya dicatat E-05 hasil gagal (KU-03).
#[utoipa::path(
    get,
    path = "/patient/v1/consultation-bookings",
    tag = "consultation-booking",
    operation_id = "consultation_booking_list",
    security(("bearer" = [])),
    params(ConsultationHistoryParams),
    responses(
        (status = 200, description = "Riwayat konsultasi milik pemanggil (kosong bila belum ada).", body = ConsultationHistoryEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: penerima layanan tidak ada atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: parameter tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_bookings(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<ConsultationHistoryParams>, QueryRejection>,
) -> Response {
    let invalid = |field: &str| {
        OrderingError::Validation(vec![FieldError::new(
            field,
            "invalid_format",
            "Parameter tidak valid",
        )])
    };
    let Query(p) = tri!(&state, cid, params.map_err(|_| invalid("$query")));
    let uuid = |raw: Option<&str>, field: &str| {
        raw.map(Uuid::parse_str)
            .transpose()
            .map_err(|_| invalid(field))
    };
    let care_recipient_id = tri!(
        &state,
        cid,
        uuid(p.care_recipient_id.as_deref(), "care_recipient_id")
    );
    let after = tri!(&state, cid, uuid(p.cursor.as_deref(), "cursor"));
    let q = HistoryQuery {
        care_recipient_id,
        status: p.status.map(Into::into),
        after,
        limit: p.limit,
    };
    let (items, meta) = tri!(
        &state,
        cid,
        history::list(&ctx(&state), &principal, q).await
    );
    let data = tri!(
        &state,
        cid,
        items
            .into_iter()
            .map(ConsultationHistoryItemDto::from_item)
            .collect::<Result<Vec<_>, _>>()
    );
    no_store(ApiSuccess(Success::page(data, meta).with_correlation_id(cid)).into_response())
}

/// Detail pesanan sesi konsultasi milik pemanggil. Keluhan awal tidak dikembalikan. Pesanan akun lain dijawab `3001`
/// yang sama dengan "tidak ada" dan percobaannya dicatat E-05 hasil gagal (KU-03, TD-1642). Membuka pesanan anggota
/// keluarga (termasuk yang sudah dihapus) dicatat E-05 sebelum detail dikirim (US-310, TD-1640). Chat baca-saja,
/// catatan final, dan resep sesi selesai belum tersedia (menunggu US-305, US-308, US-309).
#[utoipa::path(
    get,
    path = "/patient/v1/consultation-bookings/{order_id}",
    tag = "consultation-booking",
    operation_id = "consultation_booking_get",
    security(("bearer" = [])),
    params(("order_id" = String, Path, description = "ID pesanan konsultasi (UUID).")),
    responses(
        (status = 200, description = "Detail pesanan konsultasi.", body = ConsultationBookingEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: pesanan tidak ada, bukan milik akun ini, atau bukan pesanan konsultasi (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn booking_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let id = tri!(
        &state,
        cid,
        Uuid::parse_str(&raw).map_err(|_| OrderingError::NotFound)
    );
    let view = tri!(&state, cid, svc::detail(&ctx(&state), &principal, id).await);
    let dto = tri!(&state, cid, ConsultationBookingDto::from_view(view));
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

/// Membatalkan pesanan sesi konsultasi milik pemanggil yang masih "Menunggu pembayaran" (PRD §3.6, tanpa refund;
/// ADR-038 butir 3.5). Penahanan slot dilepas dan slot dapat dipesan pasien lain. Kiriman ulang atas pesanan yang sudah
/// dibatalkan pasien dijawab pesanan yang sama tanpa efek (`200`, KU-05). Pembatalan setelah membayar lewat
/// `.../cancellation-terms` dan `.../cancel-paid` (US-805). Tanpa badan permintaan.
#[utoipa::path(
    post,
    path = "/patient/v1/consultation-bookings/{order_id}/cancel",
    tag = "consultation-booking",
    operation_id = "consultation_booking_cancel",
    security(("bearer" = [])),
    params(("order_id" = String, Path, description = "ID pesanan konsultasi (UUID).")),
    responses(
        (status = 200, description = "Pesanan berstatus cancelled_by_patient (baru dibatalkan, atau sudah dibatalkan pasien sebelumnya); payment_due_at kosong.", body = ConsultationBookingEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: pesanan tidak ada, bukan milik akun ini, atau bukan pesanan konsultasi (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: pesanan tidak lagi Menunggu pembayaran (sudah dibayar, kedaluwarsa) atau status berubah bersamaan. 3227: instruksi pembayaran pesanan ini masih berlaku; selesaikan pembayaran atau tunggu sampai batas waktunya berakhir.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn booking_cancel(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let id = tri!(
        &state,
        cid,
        Uuid::parse_str(&raw).map_err(|_| OrderingError::NotFound)
    );
    let (view, _changed) = tri!(
        &state,
        cid,
        cancel_svc::cancel_unpaid(&ctx(&state), &principal, id).await
    );
    let dto = tri!(&state, cid, ConsultationBookingDto::from_view(view));
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

/// Syarat pembatalan pesanan sesi konsultasi yang sudah dibayar (US-805 AC1, AC3, AC4; TD-1604): apakah pesanan dapat
/// dibatalkan sekarang dan nominal refund yang akan diterima (RF-01: harga layanan tanpa biaya transaksi non-QRIS bila
/// sisa waktu sebelum sesi minimal PB-01; RF-02: tanpa refund). PB-01 yang dipakai = nilai yang disalin saat harga
/// dikunci (AB-17). Hanya membaca.
#[utoipa::path(
    get,
    path = "/patient/v1/consultation-bookings/{order_id}/cancellation-terms",
    tag = "consultation-booking",
    operation_id = "consultation_booking_cancellation_terms",
    security(("bearer" = [])),
    params(("order_id" = String, Path, description = "ID pesanan konsultasi (UUID).")),
    responses(
        (status = 200, description = "Syarat pembatalan; `can_cancel` false bila pesanan tidak dapat dibatalkan sesudah bayar (bukan `confirmed`, misalnya berlangsung atau status akhir, atau sesi sudah mulai).", body = CancellationTermsEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: pesanan tidak ada, bukan milik akun ini, atau bukan pesanan konsultasi (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia, atau PB-01 yang disalin saat pembayaran dibuat tidak tersedia (gagal-tertutup).", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn booking_cancellation_terms(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let id = tri!(
        &state,
        cid,
        Uuid::parse_str(&raw).map_err(|_| OrderingError::NotFound)
    );
    let terms = tri!(
        &state,
        cid,
        cancel_paid_svc::terms(&ctx(&state), &principal, id).await
    );
    let dto = tri!(
        &state,
        cid,
        CancellationTermsDto::from_terms(id, terms)
            .map_err(|_| OrderingError::Internal("timestamp_format"))
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

/// Membatalkan pesanan sesi konsultasi yang sudah dibayar (US-805 AC2, AC3; PRD §3.6 konsultasi "Terkonfirmasi →
/// Dibatalkan pasien"; TD-1604). Pasien mengirim nominal refund yang ia lihat dan konfirmasi di `cancellation-terms`.
/// Status menjadi `cancelled_by_patient`, slot sesi dilepas sehingga dapat dipesan pasien lain, dan bila nominal > 0
/// refund RF-01 dibuat otomatis (status refund tampil di `refund`). Kiriman ulang atas pesanan yang sudah dibatalkan
/// pasien dijawab pesanan yang sama tanpa efek (`200`, KU-05). Klinik penaung dan tenaga kesehatan belum diberi tahu
/// otomatis (ditangani tim Ruang Sehat).
#[utoipa::path(
    post,
    path = "/patient/v1/consultation-bookings/{order_id}/cancel-paid",
    tag = "consultation-booking",
    operation_id = "consultation_booking_cancel_paid",
    security(("bearer" = [])),
    params(("order_id" = String, Path, description = "ID pesanan konsultasi (UUID).")),
    request_body(content = CancelPaidRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Pesanan berstatus cancelled_by_patient (baru dibatalkan, atau sudah dibatalkan pasien sebelumnya); `refund` terisi bila ada refund.", body = ConsultationBookingEnvelope, content_type = "application/json"),
        (status = 400, description = "1003: badan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: pesanan tidak ada, bukan milik akun ini, atau bukan pesanan konsultasi (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: pesanan bukan Terkonfirmasi (belum dibayar, kedaluwarsa, berlangsung, selesai, dibatalkan pihak lain) atau status berubah bersamaan. 3230: nominal refund yang dikonfirmasi berbeda dari perhitungan server; muat ulang syarat pembatalan. 3231: sesi sudah dimulai.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: isian tidak valid (nominal negatif atau melebihi batas).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia, atau PB-01 yang disalin saat pembayaran dibuat tidak tersedia (gagal-tertutup).", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn booking_cancel_paid(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<CancelPaidRequest>, JsonRejection>,
) -> Response {
    let id = tri!(
        &state,
        cid,
        Uuid::parse_str(&raw).map_err(|_| OrderingError::NotFound)
    );
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    if !(0..=domain::PRICE_MAX_IDR).contains(&req.accepted_refund_idr) {
        return fail(
            &state,
            cid,
            OrderingError::Validation(vec![FieldError::new(
                "accepted_refund_idr",
                "out_of_range",
                "Nominal refund tidak valid",
            )]),
        );
    }
    let (view, _changed) = tri!(
        &state,
        cid,
        cancel_paid_svc::cancel_paid(&ctx(&state), &principal, id, req.accepted_refund_idr).await
    );
    let dto = tri!(&state, cid, ConsultationBookingDto::from_view(view));
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

/// Ruang sesi konsultasi yang dibuka pasien (US-305 AC1, US-306 AC1). Waktu bergabung dicatat server.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ConsultationRoomDto {
    /// ID pesanan (UUID).
    order_id: String,
    /// Status pesanan sesudah ruang dibuka: `in_progress` (pihak pertama yang bergabung memulai sesi).
    status: ConsultationStatusDto,
    /// `chat` | `video`.
    consultation_mode: String,
    /// Mulai sesi (ISO 8601).
    scheduled_start_at: String,
    /// Akhir sesi (ISO 8601); ruang tidak dapat dibuka sejak saat ini dan sesi tidak diperpanjang.
    scheduled_end_at: String,
    /// Waktu server saat pasien pertama kali bergabung di sesi ini (ISO 8601); membuka ulang ruang tidak mengubahnya.
    patient_joined_at: String,
    /// `true` bila tenaga kesehatan sesi sudah pernah bergabung.
    health_worker_joined: bool,
}

impl ConsultationRoomDto {
    fn from_view(v: RoomView) -> Result<Self, OrderingError> {
        let joined = v
            .attendance
            .patient_joined_at
            .ok_or(OrderingError::Internal("patient_join_missing"))?;
        Ok(Self {
            order_id: v.order_id.to_string(),
            status: v.status.into(),
            consultation_mode: v.consultation_mode,
            scheduled_start_at: ts(v.scheduled_start_at)?,
            scheduled_end_at: ts(v.scheduled_end_at)?,
            patient_joined_at: ts(joined)?,
            health_worker_joined: v.attendance.health_worker_joined_at.is_some(),
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons ruang sesi konsultasi.
    ConsultationRoomEnvelope {
        data: ConsultationRoomDto
    }
);

/// Membuka ruang sesi konsultasi milik pemanggil (US-305 AC1, US-306 AC1; PRD §3.5; ADR-016 butir 3). Hanya untuk pesanan
/// "Terkonfirmasi" atau "Berlangsung", sejak waktu mulai sampai sebelum akhir jadwal (jam server). Waktu bergabung pertama
/// pasien dicatat server; pihak pertama yang bergabung memulai sesi (`confirmed` → `in_progress`, E-09). Membuka ulang ruang
/// aman dan tidak mengubah waktu bergabung pertama (KU-05). Belum memuat isi chat atau token ruang video (menyusul). Tanpa
/// badan permintaan.
#[utoipa::path(
    post,
    path = "/patient/v1/consultation-bookings/{order_id}/room-entries",
    tag = "consultation-booking",
    operation_id = "consultation_room_entry_create",
    security(("bearer" = [])),
    params(("order_id" = String, Path, description = "ID pesanan konsultasi (UUID).")),
    responses(
        (status = 200, description = "Ruang sesi terbuka; pesanan berstatus in_progress.", body = ConsultationRoomEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: pesanan tidak ada, bukan milik akun ini, atau bukan pesanan konsultasi (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: pesanan bukan Terkonfirmasi atau Berlangsung (belum dibayar, kedaluwarsa, dibatalkan, selesai, tidak hadir) atau status berubah bersamaan. 3239: waktu mulai sesi belum tiba. 3240: waktu sesi sudah berakhir.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn room_entry(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let id = tri!(
        &state,
        cid,
        Uuid::parse_str(&raw).map_err(|_| OrderingError::NotFound)
    );
    let v = tri!(&state, cid, room::enter(&ctx(&state), &principal, id).await);
    let dto = tri!(&state, cid, ConsultationRoomDto::from_view(v));
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(complaint: Option<&str>) -> CreateConsultationBookingRequest {
        CreateConsultationBookingRequest {
            health_worker_id: Uuid::from_u128(1).to_string(),
            consultation_slot_id: Uuid::from_u128(2).to_string(),
            consultation_mode: "chat".into(),
            care_recipient_id: Uuid::from_u128(3).to_string(),
            chief_complaint: complaint.map(str::to_string),
            quoted_price_idr: 110_000,
        }
    }

    // trace: TD-1781 (setiap status konsultasi terserialisasi dengan kode DD §0.9 dan bolak-balik lewat filter riwayat)
    #[test]
    fn every_consultation_status_serializes_with_its_code_and_roundtrips() {
        for s in ConsultationStatus::ALL {
            let dto = ConsultationStatusDto::from(s);
            assert_eq!(
                serde_json::to_value(dto).unwrap(),
                serde_json::Value::String(s.as_str().to_string())
            );
            let back: ConsultationStatusDto =
                serde_json::from_value(serde_json::Value::String(s.as_str().to_string())).unwrap();
            assert_eq!(ConsultationStatus::from(back), s);
        }
        for bad in ["checked_in", "cancelled_by_system", "InProgress"] {
            assert!(
                serde_json::from_value::<ConsultationStatusDto>(serde_json::Value::String(
                    bad.into()
                ))
                .is_err(),
                "{bad}"
            );
        }
    }

    // trace: US-304 AC1 (keluhan 1-500 karakter; galat 1001 tidak menggemakan nilai, KEPUTUSAN-2292)
    #[test]
    fn invalid_complaint_is_rejected_without_echo() {
        let secret = "x".repeat(501);
        let Err(OrderingError::Validation(errors)) = parse_request(&req(Some(&secret))) else {
            panic!("expected validation error");
        };
        assert!(errors.iter().all(|e| !format!("{e:?}").contains("xxxx")));
        assert!(
            parse_request(&req(Some("  ")))
                .unwrap()
                .chief_complaint
                .is_none()
        );
        let ok = parse_request(&req(Some("Batuk"))).unwrap();
        assert_eq!(ok.chief_complaint.as_deref(), Some("Batuk"));
        assert!(!format!("{ok:?}").contains("Batuk"));
        assert!(!format!("{:?}", req(Some("Batuk"))).contains("Batuk"));
    }

    // trace: ADR-038 butir 12 (isian tidak valid = 1001 per field)
    #[test]
    fn invalid_ids_and_mode_are_listed() {
        let mut r = req(None);
        r.health_worker_id = "bukan".into();
        r.consultation_mode = "telepon".into();
        let Err(OrderingError::Validation(errors)) = parse_request(&r) else {
            panic!("expected validation error");
        };
        assert_eq!(errors.len(), 2);
    }
}
