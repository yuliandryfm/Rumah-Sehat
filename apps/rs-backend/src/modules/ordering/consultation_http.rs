//! Handler pemesanan sesi konsultasi pasien (`/patient/v1/consultation-bookings`, US-304 AC1/AC3; ADR-038 butir 12).
//! Token, status akun, dan sesi ditegakkan middleware `authz`; handler memeriksa sakelar dan batas laju lebih dulu
//! ([`svc::admit`]), lalu mengurai DTO dan memanggil satu fungsi service. Respons tidak disimpan cache. Keluhan awal
//! tidak pernah dikembalikan (hanya `has_chief_complaint`) dan tidak digemakan di galat `1001`.

use super::consultation_cancel as cancel_svc;
use super::consultation_domain::{self as cdomain, ConsultationRequest};
use super::consultation_service::{self as svc, ConsultationCtx, ConsultationView};
use super::dto::OrderStatusDto;
use super::error::OrderingError;
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, Path, State};
use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use utoipa_axum::routes;

/// Header kunci idempotensi dari aplikasi (KU-05).
const IDEMPOTENCY_KEY_HEADER: &str = "idempotency-key";

pub(super) fn patient_router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::patient(), routes!(create_booking))
        .routes(policy::patient(), routes!(booking_detail))
        .routes(policy::patient(), routes!(booking_cancel))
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

/// Pesanan sesi konsultasi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ConsultationBookingDto {
    /// ID pesanan (UUID).
    order_id: String,
    /// Nomor pesanan.
    order_number: String,
    /// Status pesanan.
    status: OrderStatusDto,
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

/// Detail pesanan sesi konsultasi milik pemanggil. Keluhan awal tidak dikembalikan.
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
/// dibatalkan pasien dijawab pesanan yang sama tanpa efek (`200`, KU-05). Pembatalan setelah membayar (US-805) belum
/// tersedia. Tanpa badan permintaan.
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
