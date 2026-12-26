//! Handler pendaftaran klinik/lab pasien (`/patient/v1/clinic-lab-registrations`, US-402; detail dan riwayat dasar
//! US-403/US-406). Token, status akun, dan sesi ditegakkan middleware `authz` sebelum handler; handler hanya mengurai
//! DTO, memanggil satu fungsi service, dan memetakan hasil ke envelope ADR-034. Respons tidak disimpan cache.

use super::cancel as cancel_svc;
use super::cancel_paid as cancel_paid_svc;
use super::domain;
use super::dto::{
    CancelPaidRequest, CancellationTermsDto, CancellationTermsEnvelope, CreateRegistrationRequest,
    ListParams, RegistrationCreatedEnvelope, RegistrationDto, RegistrationEnvelope,
    RegistrationListEnvelope,
};
use super::error::OrderingError;
use super::policy;
use super::service::{self as svc, Ctx, ListQuery};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::ErrorEnvelope;
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Json, Path, Query, State};
use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use utoipa_axum::routes;

/// Header kunci idempotensi dari aplikasi (KU-05): UUID per maksud memesan, dipakai ulang saat mengirim ulang.
const IDEMPOTENCY_KEY_HEADER: &str = "idempotency-key";

pub(super) fn patient_router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::patient(), routes!(create, list))
        .routes(policy::patient(), routes!(detail))
        .routes(policy::patient(), routes!(cancel))
        .routes(policy::patient(), routes!(cancellation_terms))
        .routes(policy::patient(), routes!(cancel_paid))
}

fn fail(state: &AppState, cid: CorrelationId, e: OrderingError) -> Response {
    // Hanya nama bagian: tanpa ID penerima layanan, harga, atau isi permintaan di log.
    match &e {
        OrderingError::Internal(what) => tracing::error!(error = *what, "registration_failed"),
        OrderingError::Partner(p) => {
            tracing::warn!(error = %p, "registration_partner_check_failed")
        }
        _ => {}
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn dto_error<E>(_: E) -> OrderingError {
    OrderingError::Internal("registration_dto")
}

fn ctx(state: &AppState) -> Ctx<'_> {
    Ctx {
        pool: state.pool(),
        clock: state.clock(),
        outbound: state.registration_outbound(),
        drafts: state.consent_draft_policy(),
    }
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

fn uuid_field(raw: &str, field: &str, message: &str) -> Result<Uuid, FieldError> {
    Uuid::parse_str(raw).map_err(|_| FieldError::new(field, "invalid_format", message))
}

fn parse_request(
    req: &CreateRegistrationRequest,
) -> Result<domain::RegistrationRequest, OrderingError> {
    let cr = uuid_field(
        &req.care_recipient_id,
        "care_recipient_id",
        "ID penerima layanan tidak valid",
    );
    let offer = uuid_field(
        &req.service_offer_id,
        "service_offer_id",
        "ID layanan tidak valid",
    );
    match (cr, offer) {
        (Ok(cr), Ok(offer)) => domain::validate(cr, offer, &req.slot_id, req.quoted_price_idr)
            .map_err(OrderingError::Validation),
        (cr, offer) => {
            let mut errors: Vec<FieldError> =
                [cr.err(), offer.err()].into_iter().flatten().collect();
            if let Err(more) =
                domain::validate(Uuid::nil(), Uuid::nil(), &req.slot_id, req.quoted_price_idr)
            {
                errors.extend(more);
            }
            Err(OrderingError::Validation(errors))
        }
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

/// Memesan pendaftaran klinik atau lab (US-402 AC1). Slot diperiksa dan ditahan di sistem rekanan selama PB-07, lalu
/// pesanan berstatus "Menunggu pembayaran" dengan ringkasan harga (tanpa PPN; tindakan tambahan dibayar di luar
/// aplikasi, AB-16). Pembayaran dibuat terpisah (US-802). Kiriman ulang dengan `Idempotency-Key` dan isian yang sama
/// mengembalikan pesanan yang sama (`200`).
#[utoipa::path(
    post,
    path = "/patient/v1/clinic-lab-registrations",
    tag = "clinic-lab-registration",
    operation_id = "clinic_lab_registration_create",
    security(("bearer" = [])),
    params(
        ("Idempotency-Key" = String, Header, description = "UUID per maksud memesan; dipakai ulang hanya untuk mengirim ulang isian yang sama (KU-05).")
    ),
    request_body(content = CreateRegistrationRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Pendaftaran dibuat; status awaiting_payment, slot ditahan sampai payment_due_at.", body = RegistrationCreatedEnvelope, content_type = "application/json"),
        (status = 200, description = "Kiriman ulang dengan Idempotency-Key dan isian yang sama: pendaftaran yang sudah ada.", body = RegistrationEnvelope, content_type = "application/json"),
        (status = 400, description = "1003: Idempotency-Key tidak ada atau bukan UUID, atau badan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: penerima layanan bukan milik akun ini atau tidak ada, atau layanan tidak ada/tidak tampil (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3006: Idempotency-Key sudah dipakai dengan isian berbeda. 3207: identitas penerima layanan belum disetujui (US-107). 3220: versi teks persetujuan pemrosesan data yang berlaku belum disetujui (US-104 AC5). 3221: persetujuan ditarik (US-1601 AC2). 3222: pemrosesan dibatasi (US-1603 AC6). 3208: jadwal tidak lagi tersedia atau bukan jadwal layanan yang dipilih (KU-09, KEPUTUSAN-2061). 3209: harga berubah; muat ulang harga (AB-15). 3213: layanan belum dapat dipesan (`bookable` false: harga tidak tersedia atau perlakuan PPN layanan belum \"Bebas PPN\", KEPUTUSAN-2062); tidak ada slot yang ditahan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 502, description = "4002: sistem rekanan tidak merespons dengan benar (KU-08). Tidak ada pesanan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: rekanan belum terhubung, parameter batas penahanan belum tersedia, atau layanan tidak tersedia (KU-08). Tidak ada pesanan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 504, description = "4001: sistem rekanan melewati batas waktu 5 detik (KU-08). Tidak ada pesanan.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn create(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    headers: HeaderMap,
    body: Result<Json<CreateRegistrationRequest>, JsonRejection>,
) -> Response {
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let key = tri!(&state, cid, idempotency_key(&headers));
    let req = tri!(&state, cid, parse_request(&req));
    let (view, created) = tri!(
        &state,
        cid,
        svc::create(&ctx(&state), &principal, key, req).await
    );
    let dto = tri!(
        &state,
        cid,
        RegistrationDto::from_view(view).map_err(dto_error)
    );
    let success = if created {
        Success::created(dto)
    } else {
        Success::ok(dto)
    };
    no_store(ApiSuccess(success.with_correlation_id(cid)).into_response())
}

/// Riwayat pendaftaran klinik/lab milik pemanggil, terbaru dulu (dasar US-406).
#[utoipa::path(
    get,
    path = "/patient/v1/clinic-lab-registrations",
    tag = "clinic-lab-registration",
    operation_id = "clinic_lab_registration_list",
    security(("bearer" = [])),
    params(ListParams),
    responses(
        (status = 200, description = "Daftar pendaftaran milik pemanggil.", body = RegistrationListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: penerima layanan bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<ListParams>, QueryRejection>,
) -> Response {
    let invalid = |field: &str| {
        OrderingError::Validation(vec![FieldError::new(
            field,
            "invalid_format",
            "Parameter tidak valid",
        )])
    };
    let Query(p) = tri!(&state, cid, params.map_err(|_| invalid("$query")));
    let care_recipient_id = tri!(
        &state,
        cid,
        p.care_recipient_id
            .as_deref()
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|_| invalid("care_recipient_id"))
    );
    let after = tri!(
        &state,
        cid,
        p.cursor
            .as_deref()
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|_| invalid("cursor"))
    );
    let q = ListQuery {
        care_recipient_id,
        status: p.status.map(Into::into),
        after,
        limit: p.limit,
    };
    let (items, meta) = tri!(&state, cid, svc::list(&ctx(&state), &principal, q).await);
    let data = tri!(
        &state,
        cid,
        items
            .into_iter()
            .map(RegistrationDto::from_view)
            .collect::<Result<Vec<_>, _>>()
            .map_err(dto_error)
    );
    no_store(ApiSuccess(Success::page(data, meta).with_correlation_id(cid)).into_response())
}

/// Detail pendaftaran milik pemanggil (dasar US-403 dan US-406). Kode check-in hanya ada saat "Terkonfirmasi".
/// Pesanan akun lain dijawab `3001` yang sama dengan "tidak ada" dan percobaannya dicatat E-05 hasil gagal (KU-03).
#[utoipa::path(
    get,
    path = "/patient/v1/clinic-lab-registrations/{order_id}",
    tag = "clinic-lab-registration",
    operation_id = "clinic_lab_registration_get",
    security(("bearer" = [])),
    params(("order_id" = String, Path, description = "ID pesanan (UUID).")),
    responses(
        (status = 200, description = "Detail pendaftaran.", body = RegistrationEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: pendaftaran tidak ada atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    // ID bukan UUID = tidak ada (404, sama dengan milik orang lain, KU-03).
    let id = tri!(
        &state,
        cid,
        Uuid::parse_str(&raw).map_err(|_| OrderingError::NotFound)
    );
    let view = tri!(&state, cid, svc::detail(&ctx(&state), &principal, id).await);
    let dto = tri!(
        &state,
        cid,
        RegistrationDto::from_view(view).map_err(dto_error)
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

/// Membatalkan pendaftaran milik pemanggil yang masih "Menunggu pembayaran" (PRD §3.6 "Pasien membatalkan sebelum
/// membayar", tanpa refund; KEPUTUSAN-2240). Penahanan slot dilepas. Kiriman ulang atas pesanan yang sudah dibatalkan
/// pasien dijawab pesanan yang sama tanpa efek (`200`, KU-05). Pembatalan setelah membayar (US-805) belum tersedia.
/// Tanpa badan permintaan.
#[utoipa::path(
    post,
    path = "/patient/v1/clinic-lab-registrations/{order_id}/cancel",
    tag = "clinic-lab-registration",
    operation_id = "clinic_lab_registration_cancel",
    security(("bearer" = [])),
    params(("order_id" = String, Path, description = "ID pesanan (UUID).")),
    responses(
        (status = 200, description = "Pendaftaran berstatus cancelled_by_patient (baru dibatalkan, atau sudah dibatalkan pasien sebelumnya); check_in_code dan payment_due_at kosong.", body = RegistrationEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: pendaftaran tidak ada atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: pendaftaran tidak lagi Menunggu pembayaran (sudah dibayar, kedaluwarsa, dibatalkan pihak lain, check-in, selesai) atau status berubah bersamaan. 3227: instruksi pembayaran pesanan ini masih berlaku; selesaikan pembayaran atau tunggu sampai batas waktunya berakhir.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn cancel(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    // ID bukan UUID = tidak ada (404, sama dengan milik orang lain, KU-03).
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
    let dto = tri!(
        &state,
        cid,
        RegistrationDto::from_view(view).map_err(dto_error)
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

/// Syarat pembatalan pesanan yang sudah dibayar (US-805 AC1, AC3, AC4): apakah pesanan dapat dibatalkan sekarang dan
/// nominal refund yang akan diterima (RF-01: harga layanan tanpa biaya transaksi non-QRIS bila sisa waktu minimal PB-01;
/// RF-02: tanpa refund). PB-01 yang dipakai = nilai saat harga dikunci (AB-17). Hanya membaca.
#[utoipa::path(
    get,
    path = "/patient/v1/clinic-lab-registrations/{order_id}/cancellation-terms",
    tag = "clinic-lab-registration",
    operation_id = "clinic_lab_registration_cancellation_terms",
    security(("bearer" = [])),
    params(("order_id" = String, Path, description = "ID pesanan (UUID).")),
    responses(
        (status = 200, description = "Syarat pembatalan; `can_cancel` false bila pesanan tidak dapat dibatalkan sesudah bayar (bukan `confirmed`, atau jadwal sudah mulai).", body = CancellationTermsEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: pendaftaran tidak ada atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia, atau parameter PB-01 yang berlaku saat pembayaran dibuat tidak tersedia (gagal-tertutup).", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn cancellation_terms(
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
        CancellationTermsDto::from_terms(id, terms).map_err(dto_error)
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

/// Membatalkan pendaftaran yang sudah dibayar (US-805 AC2, AC3; PRD §3.6 "Terkonfirmasi → Dibatalkan pasien"). Pasien
/// mengirim nominal refund yang ia lihat dan konfirmasi di `cancellation-terms`. Status menjadi `cancelled_by_patient`,
/// penahanan slot dilepas, dan bila nominal > 0 refund RF-01 dibuat otomatis (status refund tampil di `refund`).
/// Kiriman ulang atas pesanan yang sudah dibatalkan pasien dijawab pesanan yang sama tanpa efek (`200`, KU-05).
/// Rekanan diberi tahu manual oleh tim Ruang Sehat (TD-750(c)).
#[utoipa::path(
    post,
    path = "/patient/v1/clinic-lab-registrations/{order_id}/cancel-paid",
    tag = "clinic-lab-registration",
    operation_id = "clinic_lab_registration_cancel_paid",
    security(("bearer" = [])),
    params(("order_id" = String, Path, description = "ID pesanan (UUID).")),
    request_body(content = CancelPaidRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Pendaftaran berstatus cancelled_by_patient (baru dibatalkan, atau sudah dibatalkan pasien sebelumnya); `refund` terisi bila ada refund.", body = RegistrationEnvelope, content_type = "application/json"),
        (status = 400, description = "1003: badan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: pendaftaran tidak ada atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: pendaftaran bukan Terkonfirmasi (belum dibayar, kedaluwarsa, check-in, selesai, dibatalkan pihak lain) atau status berubah bersamaan. 3230: nominal refund yang dikonfirmasi berbeda dari perhitungan server; muat ulang syarat pembatalan. 3231: jadwal sudah dimulai.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (nominal negatif atau melebihi batas).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia, atau parameter PB-01 yang berlaku saat pembayaran dibuat tidak tersedia (gagal-tertutup).", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn cancel_paid(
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
    let dto = tri!(
        &state,
        cid,
        RegistrationDto::from_view(view).map_err(dto_error)
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}
