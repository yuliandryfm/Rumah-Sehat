//! Handler Partner Integration API v1 (`/partner/v1`, KEPUTUSAN-120; US-1401, US-1402; ADR-014). Klien integrasi
//! (realm `integrasi`, client credentials) dan rekanannya sudah ditegakkan middleware `authz` ([`PartnerClient`]);
//! `partner_id` di isi pesan tidak dikenal (ditolak `422`), rekanan selalu dari kredensial (ADR-014 butir 3).
//!
//! Urutan pesan masuk: batas laju per rekanan (`429` `1006`), header `Idempotency-Key` (`400` `1003`),
//! `Content-Type: application/json` (`415` `1004`), badan dibatasi 512 KiB sebelum dibaca penuh dan berbatas waktu baca
//! (`413` `1005`), JSON (`400` `1003`), validasi seluruh isian (`422` `1001`, satu isian salah menolak seluruh pesan),
//! lalu satu transaksi dengan kunci idempotensi (kiriman ulang = respons sama; isi berbeda `409` `3006`). Penolakan pesan
//! rekanan terautentikasi dicatat di `integration_error_log` (US-1402 AC2) tanpa nilai dari pesan.
//!
//! US-1917 AC4 (KEPUTUSAN-1788): `POST /partner/v1/corporate-attendance` memakai urutan yang sama; isinya dicatat modul
//! korporat (`corporate::api::record_partner_attendance`) di transaksi beraudit yang sama dengan kunci idempotensi.
//!
//! US-404 (KEPUTUSAN-1825): `POST /partner/v1/registration-status` memakai urutan yang sama; status check-in/selesai
//! pendaftaran klinik/lab diterapkan modul pemesanan (`ordering::api::apply_partner_status_in_tx`).

use super::api::PartnerApiServices;
use super::domain::{self, MAX_BODY_BYTES, RawSlot};
use super::error::GatewayError;
use super::monitoring;
use super::repo::{self, NewErrorLog};
use super::service::{self, Idempotency, SyncMessage};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::catalog::api::{self as catalog, PartnerSlotView};
use crate::modules::corporate::api as corporate;
use crate::modules::ordering::api as ordering;
use crate::openapi::{ErrorEnvelope, envelope_schema};
use crate::rate_limit::Verdict;
use authz::{PartnerClient, Policy, PolicyRouter};
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, Request, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use envelope::{ApiError, FieldError, Success};
use foundation::{CorrelationId, Uuid};
use http_body_util::{BodyExt, LengthLimitError, Limited};
use observability::security;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use utoipa_axum::routes;

/// Path pesan perubahan slot.
pub(super) const SLOT_CHANGES_ROUTE: &str = "/partner/v1/slot-changes";
/// Pola path snapshot slot satu layanan.
pub(super) const SLOT_SNAPSHOT_ROUTE: &str = "/partner/v1/services/{service_external_id}/slots";
/// Pola path baca satu slot.
pub(super) const SLOT_READ_ROUTE: &str = "/partner/v1/slots/{external_id}";

/// Path pesan kehadiran peserta pesanan korporat (US-1917 AC4).
pub(super) const CORPORATE_ATTENDANCE_ROUTE: &str = "/partner/v1/corporate-attendance";

/// Path pesan status pendaftaran klinik/lab (US-404).
pub(super) const REGISTRATION_STATUS_ROUTE: &str = "/partner/v1/registration-status";

/// Header kunci idempotensi (KEPUTUSAN-126).
pub(super) const IDEMPOTENCY_KEY_HEADER: &str = "idempotency-key";

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(Policy::partner_client(), routes!(slot_changes))
        .routes(Policy::partner_client(), routes!(slot_snapshot))
        .routes(Policy::partner_client(), routes!(slot_read))
        .routes(Policy::partner_client(), routes!(corporate_attendance))
        .routes(Policy::partner_client(), routes!(registration_status))
        .merge(super::lab_http::router())
}

/// Satu slot di pesan perubahan.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SlotUpsertDto {
    /// ID slot di sistem rekanan (unik per rekanan di antara slot aktif).
    #[schema(
        pattern = "^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$",
        example = "slot-20270301-0900"
    )]
    external_id: String,
    /// ID pilihan layanan Ruang Sehat yang diberikan saat onboarding (KEPUTUSAN-2061; UUID, huruf besar disimpan
    /// sebagai huruf kecil). ID lain tetap disimpan, tetapi slotnya tidak tampil ke pasien (lihat
    /// `unmapped_service_external_ids` di respons).
    #[schema(
        pattern = "^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$",
        example = "0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b"
    )]
    service_external_id: String,
    /// Waktu mulai, RFC 3339 dengan offset zona.
    #[schema(format = DateTime, example = "2027-03-01T09:00:00+07:00")]
    start_at: String,
    /// Waktu selesai (setelah `start_at`), RFC 3339 dengan offset zona.
    #[schema(format = DateTime, example = "2027-03-01T09:30:00+07:00")]
    end_at: String,
    /// Kuota total slot (0-100000); tidak dikirim bila sistem rekanan tidak memakai kuota.
    #[serde(default)]
    #[schema(minimum = 0, maximum = 100000, example = 10)]
    capacity: Option<i64>,
    /// Sisa kuota (0-100000, tidak melebihi `capacity`).
    #[serde(default)]
    #[schema(minimum = 0, maximum = 100000, example = 3)]
    available_count: Option<i64>,
}

/// Slot yang dihapus rekanan.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SlotRemovalDto {
    /// ID slot di sistem rekanan.
    #[schema(
        pattern = "^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$",
        example = "slot-20270301-1000"
    )]
    external_id: String,
}

/// Pesan perubahan slot: 1-500 butir gabungan `upserts` dan `removals`, ID slot tidak berulang. Tanpa `partner_id`:
/// rekanan dari kredensial.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SlotChangesRequest {
    /// Slot baru atau yang berubah.
    #[serde(default)]
    #[schema(max_items = 500)]
    upserts: Vec<SlotUpsertDto>,
    /// Slot yang dihapus di sistem rekanan (ID yang tidak dikenal dilewati).
    #[serde(default)]
    #[schema(max_items = 500)]
    removals: Vec<SlotRemovalDto>,
}

/// Satu slot di snapshot layanan.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SnapshotSlotDto {
    /// ID slot di sistem rekanan.
    #[schema(
        pattern = "^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$",
        example = "slot-20270301-0900"
    )]
    external_id: String,
    /// Waktu mulai, RFC 3339 dengan offset zona.
    #[schema(format = DateTime, example = "2027-03-01T09:00:00+07:00")]
    start_at: String,
    /// Waktu selesai (setelah `start_at`), RFC 3339 dengan offset zona.
    #[schema(format = DateTime, example = "2027-03-01T09:30:00+07:00")]
    end_at: String,
    /// Kuota total slot (0-100000).
    #[serde(default)]
    #[schema(minimum = 0, maximum = 100000, example = 10)]
    capacity: Option<i64>,
    /// Sisa kuota (0-100000, tidak melebihi `capacity`).
    #[serde(default)]
    #[schema(minimum = 0, maximum = 100000, example = 3)]
    available_count: Option<i64>,
}

/// Snapshot lengkap slot satu layanan (0-2000 slot). Slot aktif layanan itu yang tidak dikirim dihapus.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SlotSnapshotRequest {
    /// Seluruh slot layanan ini yang berlaku di sistem rekanan.
    #[schema(max_items = 2000)]
    slots: Vec<SnapshotSlotDto>,
}

/// Hasil satu pesan sinkron (kiriman ulang dengan kunci yang sama mengembalikan isi yang sama).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct SlotSyncResultDto {
    /// Slot baru atau diperbarui.
    #[schema(example = 1)]
    upserted_count: u64,
    /// Slot aktif yang dihapus.
    #[schema(example = 0)]
    removed_count: u64,
    /// Waktu sinkron (jam server).
    #[schema(format = DateTime, example = "2027-03-01T02:00:00Z")]
    synced_at: String,
    /// ID layanan di pesan ini (layanan dari slot yang disimpan) yang bukan ID pilihan layanan klinik/lab Ruang Sehat
    /// milik rekanan ini: slotnya tersimpan, tetapi tidak tampil ke pasien dan tidak dapat dipesan sampai rekanan
    /// mengirim ulang slot itu dengan `service_external_id` = ID pilihan layanan yang diberikan saat onboarding
    /// (KEPUTUSAN-2061). Kosong bila semua terpetakan. Unik, urut naik.
    #[schema(example = json!([]))]
    unmapped_service_external_ids: Vec<String>,
}

/// Slot aktif rekanan pemanggil.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct SlotDto {
    #[schema(example = "slot-20270301-0900")]
    external_id: String,
    #[schema(example = "svc-umum")]
    service_external_id: String,
    #[schema(format = DateTime, example = "2027-03-01T02:00:00Z")]
    start_at: String,
    #[schema(format = DateTime, example = "2027-03-01T02:30:00Z")]
    end_at: String,
    /// Zona waktu rekanan (IANA), untuk tampilan jadwal.
    #[schema(example = "Asia/Jakarta")]
    time_zone: String,
    #[schema(required, example = 10)]
    capacity: Option<i32>,
    #[schema(required, example = 3)]
    available_count: Option<i32>,
    /// Waktu sinkron terakhir.
    #[schema(format = DateTime, example = "2027-03-01T02:00:00Z")]
    synced_at: String,
}

envelope_schema!(
    /// Hasil pesan sinkron slot.
    SlotSyncResultEnvelope {
        data: SlotSyncResultDto
    }
);
envelope_schema!(
    /// Slot aktif rekanan pemanggil.
    SlotEnvelope { data: SlotDto }
);

pub(super) fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn ok<T: Serialize>(cid: CorrelationId, d: T) -> Response {
    no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response())
}

/// Jawaban `200` untuk pesan rekanan yang diterima, sekaligus mencatat sinkron berhasil (US-1405 AC1, A18.6). Gagal
/// mencatat tidak mengubah jawaban.
pub(super) async fn accepted<T: Serialize>(
    state: &AppState,
    cid: CorrelationId,
    client: &PartnerClient,
    d: T,
) -> Response {
    monitoring::note_success(state.pool(), client.partner_id(), state.clock().now()).await;
    ok(cid, d)
}

fn fail(state: &AppState, cid: CorrelationId, e: GatewayError) -> Response {
    if let GatewayError::Internal(what) = &e {
        tracing::error!(error = *what, "partner_api_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

/// Detail log galat: nama isian dan kode aturan saja (DD A18.4), paling banyak 40 butir.
fn error_detail(e: &GatewayError) -> Option<Value> {
    let fields = e.field_errors();
    if fields.is_empty() {
        return None;
    }
    let items: Vec<Value> = fields
        .iter()
        .take(40)
        .map(|f| json!({"field": f.field, "code": f.code}))
        .collect();
    Some(json!({"fields": items, "truncated": fields.len() > 40}))
}

/// Menolak pesan rekanan terautentikasi dan mencatatnya di log galat integrasi (US-1402 AC2). Kegagalan pencatatan tidak
/// mengubah jawaban.
pub(super) async fn reject(
    state: &AppState,
    cid: CorrelationId,
    client: &PartnerClient,
    message_type: &'static str,
    e: GatewayError,
) -> Response {
    let loggable = !matches!(
        e,
        GatewayError::RateLimited | GatewayError::Unavailable | GatewayError::Internal(_)
    );
    if loggable {
        let code = e.response_code();
        let status = i16::try_from(e.http_status_code()).unwrap_or(500);
        let entry = NewErrorLog {
            created_at: state.clock().now(),
            partner_id: client.partner_id(),
            message_type,
            error_code: code.as_str(),
            http_status: status,
            detail: error_detail(&e),
            correlation_id: cid,
        };
        if repo::insert_error_log(state.pool(), &entry).await.is_err() {
            tracing::warn!(message_type, "integration_error_log_failed");
        }
        // US-1405 (A18.6): setiap baris log galat adalah pesan gagal untuk kesehatan integrasi rekanan.
        monitoring::note_failure(state.pool(), client.partner_id(), entry.created_at).await;
    }
    fail(state, cid, e)
}

pub(super) fn services(state: &AppState) -> Result<&PartnerApiServices, GatewayError> {
    // Penegak menjawab 404 lebih dulu bila API tidak diaktifkan; ini pertahanan berlapis.
    state.partner_api().ok_or(GatewayError::NotFound)
}

pub(super) fn rate_limit(
    services: &PartnerApiServices,
    client: &PartnerClient,
    route: &str,
) -> Result<(), GatewayError> {
    if let Verdict::Limited { first } = services.limiter.check(client.partner_id()) {
        if first {
            security::rate_limited(None, route);
        }
        return Err(GatewayError::RateLimited);
    }
    Ok(())
}

fn idempotency_key(headers: &HeaderMap) -> Result<String, GatewayError> {
    let mut values = headers.get_all(IDEMPOTENCY_KEY_HEADER).iter();
    let (Some(v), None) = (values.next(), values.next()) else {
        return Err(GatewayError::BadRequest);
    };
    let key = v.to_str().map_err(|_| GatewayError::BadRequest)?;
    if !domain::valid_idempotency_key(key) {
        return Err(GatewayError::BadRequest);
    }
    Ok(key.to_owned())
}

fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json"))
}

/// Pesan masuk yang sudah dibaca: kunci idempotensi, hash permintaan, dan byte badan asli.
pub(super) struct Inbound {
    pub(super) key: String,
    pub(super) hash: [u8; 32],
    pub(super) body: Bytes,
}

pub(super) async fn read_message(
    services: &PartnerApiServices,
    request: Request,
) -> Result<Inbound, GatewayError> {
    let (parts, body) = request.into_parts();
    let key = idempotency_key(&parts.headers)?;
    let body = read_body(services, &parts.headers, body).await?;
    let hash = domain::request_hash(parts.method.as_str(), parts.uri.path(), &body);
    Ok(Inbound { key, hash, body })
}

/// Badan JSON permintaan tanpa kunci idempotensi: permintaan yang jawabannya tidak disimpan (slot unggah berkas, yang
/// memuat URL bertanda tangan). Batas jenis, ukuran, dan waktu baca sama dengan pesan berkunci.
pub(super) async fn read_unkeyed(
    services: &PartnerApiServices,
    request: Request,
) -> Result<Bytes, GatewayError> {
    let (parts, body) = request.into_parts();
    read_body(services, &parts.headers, body).await
}

async fn read_body(
    services: &PartnerApiServices,
    headers: &HeaderMap,
    body: axum::body::Body,
) -> Result<Bytes, GatewayError> {
    if !is_json(headers) {
        return Err(GatewayError::UnsupportedMediaType);
    }
    let declared = headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > MAX_BODY_BYTES as u64) {
        return Err(GatewayError::PayloadTooLarge);
    }
    let read = tokio::time::timeout(
        services.body_read_timeout,
        Limited::new(body, MAX_BODY_BYTES).collect(),
    )
    .await;
    match read {
        Err(_) => Err(GatewayError::BadRequest),
        Ok(Err(e)) if e.downcast_ref::<LengthLimitError>().is_some() => {
            Err(GatewayError::PayloadTooLarge)
        }
        Ok(Err(_)) => Err(GatewayError::BadRequest),
        Ok(Ok(collected)) => Ok(collected.to_bytes()),
    }
}

/// JSON tidak sah = `400` `1003`; isian hilang, bertipe salah, atau tidak dikenal (termasuk `partner_id`) = `422` `1001`.
pub(super) fn parse<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, GatewayError> {
    serde_json::from_slice(body).map_err(|e| match e.classify() {
        serde_json::error::Category::Data => GatewayError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => GatewayError::BadRequest,
    })
}

macro_rules! tri {
    ($state:expr, $cid:expr, $client:expr, $kind:expr, $e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return reject($state, $cid, $client, $kind, e).await,
        }
    };
}

/// Perubahan slot dan kuota dari sistem rekanan (US-1402 AC1): slot baru atau berubah (`upserts`) dan slot yang dihapus
/// (`removals`). Seluruh pesan diterapkan atau seluruhnya ditolak (ADR-014 butir 4). Wajib `Idempotency-Key`: kiriman
/// ulang dengan kunci dan isi yang sama mengembalikan hasil yang sama tanpa efek kedua (kunci disimpan 7 hari).
#[utoipa::path(
    post,
    path = "/partner/v1/slot-changes",
    tag = "partner-slots",
    operation_id = "partner_slot_changes",
    security(("bearer" = [])),
    params(
        ("Idempotency-Key" = String, Header, description = "Kunci unik per pesan dari rekanan: 1-128 karakter ASCII terlihat. Dipakai ulang hanya untuk mengirim ulang pesan yang sama.")
    ),
    request_body(content = SlotChangesRequest, content_type = "application/json", description = "Maks. 524.288 byte."),
    responses(
        (status = 200, description = "Pesan diterapkan (atau kiriman ulang pesan yang sama).", body = SlotSyncResultEnvelope, content_type = "application/json"),
        (status = 400, description = "1003: JSON tidak sah, Idempotency-Key tidak ada atau tidak sah, atau badan tidak terbaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "2001: token tidak sah, bukan realm integrasi, atau klien tidak aktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: Partner Integration API tidak diaktifkan di lingkungan ini.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3006: Idempotency-Key sudah dipakai dengan isi berbeda.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan melebihi 524.288 byte.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "1004: Content-Type bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: isian tidak valid; seluruh pesan ditolak.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "1006: batas laju klien terlampaui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "9001: galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia; kirim ulang dengan kunci yang sama.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn slot_changes(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    client: PartnerClient,
    request: Request,
) -> Response {
    const KIND: &str = "slot_changes";
    let services = tri!(&state, cid, &client, KIND, services(&state));
    tri!(
        &state,
        cid,
        &client,
        KIND,
        rate_limit(services, &client, SLOT_CHANGES_ROUTE)
    );
    let inbound = tri!(
        &state,
        cid,
        &client,
        KIND,
        read_message(services, request).await
    );
    let req: SlotChangesRequest = tri!(&state, cid, &client, KIND, parse(&inbound.body));
    let upserts: Vec<RawSlot<'_>> = req
        .upserts
        .iter()
        .map(|s| RawSlot {
            external_id: &s.external_id,
            service_external_id: &s.service_external_id,
            start_at: &s.start_at,
            end_at: &s.end_at,
            capacity: s.capacity,
            available_count: s.available_count,
        })
        .collect();
    let removals: Vec<&str> = req
        .removals
        .iter()
        .map(|r| r.external_id.as_str())
        .collect();
    let changes = tri!(
        &state,
        cid,
        &client,
        KIND,
        domain::slot_changes(&upserts, &removals).map_err(GatewayError::Validation)
    );
    let data = tri!(
        &state,
        cid,
        &client,
        KIND,
        service::sync(
            state.pool(),
            state.clock(),
            &client,
            Idempotency {
                key: &inbound.key,
                request_hash: inbound.hash,
            },
            SyncMessage::Changes(changes),
        )
        .await
    );
    accepted(&state, cid, &client, data).await
}

/// Snapshot lengkap slot satu layanan rekanan (ADR-014 butir 6, rekonsiliasi): slot yang dikirim disimpan, dan slot aktif
/// layanan itu yang tidak dikirim dihapus. Snapshot kosong menghapus semua slot layanan itu. Wajib `Idempotency-Key`.
#[utoipa::path(
    put,
    path = "/partner/v1/services/{service_external_id}/slots",
    tag = "partner-slots",
    operation_id = "partner_slot_snapshot",
    security(("bearer" = [])),
    params(
        ("service_external_id" = String, Path, pattern = "^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$", description = "ID pilihan layanan Ruang Sehat dari onboarding (KEPUTUSAN-2061; UUID huruf besar diperlakukan sama dengan huruf kecil)."),
        ("Idempotency-Key" = String, Header, description = "Kunci unik per pesan dari rekanan: 1-128 karakter ASCII terlihat.")
    ),
    request_body(content = SlotSnapshotRequest, content_type = "application/json", description = "Maks. 524.288 byte."),
    responses(
        (status = 200, description = "Snapshot diterapkan (atau kiriman ulang pesan yang sama).", body = SlotSyncResultEnvelope, content_type = "application/json"),
        (status = 400, description = "1003: JSON tidak sah, Idempotency-Key tidak ada atau tidak sah, atau badan tidak terbaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "2001: token tidak sah, bukan realm integrasi, atau klien tidak aktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: Partner Integration API tidak diaktifkan di lingkungan ini.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3006: Idempotency-Key sudah dipakai dengan isi berbeda.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan melebihi 524.288 byte.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "1004: Content-Type bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: isian atau ID layanan tidak valid; seluruh pesan ditolak.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "1006: batas laju klien terlampaui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "9001: galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia; kirim ulang dengan kunci yang sama.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn slot_snapshot(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    client: PartnerClient,
    Path(service_external_id): Path<String>,
    request: Request,
) -> Response {
    const KIND: &str = "slot_snapshot";
    let services = tri!(&state, cid, &client, KIND, services(&state));
    tri!(
        &state,
        cid,
        &client,
        KIND,
        rate_limit(services, &client, SLOT_SNAPSHOT_ROUTE)
    );
    let inbound = tri!(
        &state,
        cid,
        &client,
        KIND,
        read_message(services, request).await
    );
    let req: SlotSnapshotRequest = tri!(&state, cid, &client, KIND, parse(&inbound.body));
    let path_ok = domain::valid_external_id(&service_external_id);
    let raw: Vec<RawSlot<'_>> = req
        .slots
        .iter()
        .map(|s| RawSlot {
            external_id: &s.external_id,
            service_external_id: &service_external_id,
            start_at: &s.start_at,
            end_at: &s.end_at,
            capacity: s.capacity,
            available_count: s.available_count,
        })
        .collect();
    let validated = match (path_ok, domain::slot_snapshot(&raw)) {
        (true, Ok(slots)) => Ok(slots),
        (path_ok, result) => {
            let mut errors = Vec::new();
            if !path_ok {
                errors.push(FieldError::new(
                    "service_external_id",
                    "invalid_format",
                    "ID layanan tidak valid",
                ));
            }
            errors.extend(result.err().unwrap_or_default());
            Err(GatewayError::Validation(errors))
        }
    };
    let slots = tri!(&state, cid, &client, KIND, validated);
    let data = tri!(
        &state,
        cid,
        &client,
        KIND,
        service::sync(
            state.pool(),
            state.clock(),
            &client,
            Idempotency {
                key: &inbound.key,
                request_hash: inbound.hash,
            },
            SyncMessage::Snapshot {
                // Bentuk sama dengan isian slot (UUID huruf kecil), agar cakupan hapus snapshot sama dengan yang disimpan.
                service_external_id: domain::canonical_service_external_id(&service_external_id),
                slots,
            },
        )
        .await
    );
    accepted(&state, cid, &client, data).await
}

fn ts(t: time::OffsetDateTime) -> Result<String, GatewayError> {
    t.format(&Rfc3339)
        .map_err(|_| GatewayError::Internal("partner_slot_timestamp_format"))
}

fn slot_dto(v: PartnerSlotView) -> Result<SlotDto, GatewayError> {
    Ok(SlotDto {
        start_at: ts(v.start_at)?,
        end_at: ts(v.end_at)?,
        synced_at: ts(v.synced_at)?,
        external_id: v.external_id,
        service_external_id: v.service_external_id,
        time_zone: v.time_zone,
        capacity: v.capacity,
        available_count: v.available_count,
    })
}

/// Slot aktif milik rekanan pemanggil, untuk memeriksa hasil sinkron (US-1401 AC1: lingkungan uji). Slot rekanan lain,
/// yang sudah dihapus, atau yang tidak ada dijawab `404` yang sama (KU-03).
#[utoipa::path(
    get,
    path = "/partner/v1/slots/{external_id}",
    tag = "partner-slots",
    operation_id = "partner_slot_read",
    security(("bearer" = [])),
    params(("external_id" = String, Path, pattern = "^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$", description = "ID slot di sistem rekanan.")),
    responses(
        (status = 200, description = "Slot aktif milik rekanan pemanggil.", body = SlotEnvelope, content_type = "application/json"),
        (status = 401, description = "2001: token tidak sah, bukan realm integrasi, atau klien tidak aktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: slot tidak ada atau bukan milik rekanan ini, atau API tidak diaktifkan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "1006: batas laju klien terlampaui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "9001: galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn slot_read(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    client: PartnerClient,
    Path(external_id): Path<String>,
) -> Response {
    let result = async {
        let services = services(&state)?;
        rate_limit(services, &client, SLOT_READ_ROUTE)?;
        if !domain::valid_external_id(&external_id) {
            return Err(GatewayError::NotFound);
        }
        let view = catalog::own_partner_slot(state.pool(), client.scope(), &external_id)
            .await
            .map_err(|e| match e {
                catalog::CatalogError::Database => GatewayError::Unavailable,
                _ => GatewayError::Internal("partner_slot_read"),
            })?
            .ok_or(GatewayError::NotFound)?;
        slot_dto(view)
    }
    .await;
    match result {
        Ok(dto) => accepted(&state, cid, &client, dto).await,
        Err(e) => fail(&state, cid, e),
    }
}

/// Status kehadiran yang dicatat klinik (KEPUTUSAN-1788).
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PartnerAttendanceStatusDto {
    /// Hadir: peserta datang dan pemeriksaan dimulai pada hari layanan.
    Attended,
    /// Tidak hadir.
    Absent,
}

impl From<PartnerAttendanceStatusDto> for corporate::AttendanceStatus {
    fn from(s: PartnerAttendanceStatusDto) -> Self {
        match s {
            PartnerAttendanceStatusDto::Attended => Self::Attended,
            PartnerAttendanceStatusDto::Absent => Self::Absent,
        }
    }
}

/// Kehadiran satu peserta.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PartnerAttendanceRecordDto {
    /// `participants[].participant_ref` dari webhook `order_scheduled`/`order_rescheduled` (ID peserta dalam pesanan
    /// itu).
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    participant_ref: String,
    status: PartnerAttendanceStatusDto,
    /// Identitas peserta sudah dicocokkan di lokasi layanan (US-1915 AC4). Hanya untuk `attended`; bawaan `false`.
    /// Hasil lab lengkap peserta baru dirilis ke akunnya bila catatan berlaku Hadir dan `true`.
    #[serde(default)]
    identity_confirmed: bool,
}

/// Pesan kehadiran peserta pesanan korporat: 1-500 catatan, setiap `participant_ref` sekali, boleh lintas pesanan
/// selama semuanya pesanan yang dilaksanakan rekanan pemanggil. Tanpa `partner_id`: rekanan dari kredensial.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PartnerAttendanceRequest {
    #[schema(min_items = 1, max_items = 500)]
    records: Vec<PartnerAttendanceRecordDto>,
}

/// Hasil pesan kehadiran (kiriman ulang dengan kunci yang sama mengembalikan isi yang sama).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerAttendanceResultDto {
    /// Peserta yang kehadirannya baru dicatat atau berubah.
    #[schema(example = 3)]
    recorded_count: u64,
    /// Peserta yang statusnya sama dengan yang sudah tercatat.
    #[schema(example = 0)]
    unchanged_count: u64,
    /// Waktu pesan diterima (jam server).
    #[schema(format = DateTime, example = "2027-03-01T02:00:00Z")]
    received_at: String,
}

envelope_schema!(
    /// Hasil pesan kehadiran.
    PartnerAttendanceResultEnvelope {
        data: PartnerAttendanceResultDto
    }
);

fn attendance_records(
    req: PartnerAttendanceRequest,
) -> Result<Vec<corporate::PartnerAttendanceRecord>, GatewayError> {
    let mut errors = Vec::new();
    let mut out = Vec::with_capacity(req.records.len());
    for (i, r) in req.records.into_iter().enumerate() {
        match Uuid::parse_str(&r.participant_ref) {
            Ok(id) => out.push(corporate::PartnerAttendanceRecord {
                participant_ref: id,
                status: r.status.into(),
                identity_confirmed: r.identity_confirmed,
            }),
            Err(_) => errors.push(FieldError::new(
                format!("records[{i}].participant_ref"),
                "invalid_format",
                "Rujukan peserta bukan UUID",
            )),
        }
    }
    if errors.is_empty() {
        corporate::validate_partner_records(&out).map_err(GatewayError::Validation)?;
        Ok(out)
    } else {
        Err(GatewayError::Validation(errors))
    }
}

/// Kehadiran peserta pesanan korporat yang dilaksanakan rekanan pemanggil (US-1917 AC4, US-1912; KEPUTUSAN-1788):
/// `attended` = peserta datang dan pemeriksaan dimulai pada hari layanan, `absent` = tidak hadir. Peserta dirujuk dengan
/// `participant_ref` dari webhook `order_scheduled`/`order_rescheduled`. Hanya untuk pesanan Terjadwal atau Selesai dan
/// mulai hari pelaksanaan (tanggal jadwal di zona waktu jadwal). Mengirim status lain (atau konfirmasi identitas lain)
/// untuk peserta yang sama menggantikan catatan sebelumnya (koreksi). `identity_confirmed: true` menyatakan identitas
/// peserta sudah dicocokkan di lokasi (US-1915 AC4); hanya boleh bersama `attended` (bersama `absent` = 422), bawaan
/// `false`. Hasil lab lengkap peserta (`POST /partner/v1/corporate-lab-results`) tampil di akunnya hanya selama catatan
/// berlaku `attended` dengan `identity_confirmed: true`; koreksi ke `absent` atau ke `identity_confirmed: false`
/// menyembunyikannya lagi. Rujukan yang tidak dikenal, termasuk peserta pesanan rekanan lain, menolak seluruh pesan dengan
/// jawaban yang sama (ADR-014 butir 3). Wajib `Idempotency-Key` (kunci disimpan 7 hari). Tanpa data kesehatan.
#[utoipa::path(
    post,
    path = "/partner/v1/corporate-attendance",
    tag = "partner-corporate-orders",
    operation_id = "partner_corporate_attendance",
    security(("bearer" = [])),
    params(
        ("Idempotency-Key" = String, Header, description = "Kunci unik per pesan dari rekanan: 1-128 karakter ASCII terlihat. Dipakai ulang hanya untuk mengirim ulang pesan yang sama.")
    ),
    request_body(content = PartnerAttendanceRequest, content_type = "application/json", description = "Maks. 524.288 byte."),
    responses(
        (status = 200, description = "Kehadiran tersimpan (atau kiriman ulang pesan yang sama, atau tidak ada perubahan).", body = PartnerAttendanceResultEnvelope, content_type = "application/json"),
        (status = 400, description = "1003: JSON tidak sah, Idempotency-Key tidak ada atau tidak sah, atau badan tidak terbaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "2001: token tidak sah, bukan realm integrasi, atau klien tidak aktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: Partner Integration API tidak diaktifkan di lingkungan ini.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3006: Idempotency-Key sudah dipakai dengan isi berbeda. 3290: pesanan peserta belum Terjadwal atau Selesai. 3291: hari pelaksanaan belum tiba.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan melebihi 524.288 byte.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "1004: Content-Type bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: isian tidak valid (jumlah catatan, rujukan bukan UUID, berulang, atau tidak dikenal untuk rekanan ini, status tidak dikenal, konfirmasi identitas untuk peserta yang tidak hadir `records[i].identity_confirmed`); seluruh pesan ditolak.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "1006: batas laju klien terlampaui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "9001: galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia; kirim ulang dengan kunci yang sama.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn corporate_attendance(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    client: PartnerClient,
    request: Request,
) -> Response {
    const KIND: &str = "corporate_attendance";
    let services = tri!(&state, cid, &client, KIND, services(&state));
    tri!(
        &state,
        cid,
        &client,
        KIND,
        rate_limit(services, &client, CORPORATE_ATTENDANCE_ROUTE)
    );
    let inbound = tri!(
        &state,
        cid,
        &client,
        KIND,
        read_message(services, request).await
    );
    let req: PartnerAttendanceRequest = tri!(&state, cid, &client, KIND, parse(&inbound.body));
    let records = tri!(&state, cid, &client, KIND, attendance_records(req));
    let data = tri!(
        &state,
        cid,
        &client,
        KIND,
        service::record_attendance(
            state.pool(),
            state.clock(),
            &client,
            Idempotency {
                key: &inbound.key,
                request_hash: inbound.hash,
            },
            records,
        )
        .await
    );
    accepted(&state, cid, &client, data).await
}

/// Status pendaftaran yang dikirim sistem rekanan.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PartnerRegistrationStatusDto {
    /// Pasien datang dan kode check-in dipindai/dimasukkan (hanya pada tanggal jadwal, zona waktu jadwal).
    CheckedIn,
    /// Layanan selesai (hanya setelah check-in).
    Completed,
}

impl From<PartnerRegistrationStatusDto> for ordering::PartnerReportedStatus {
    fn from(s: PartnerRegistrationStatusDto) -> Self {
        match s {
            PartnerRegistrationStatusDto::CheckedIn => Self::CheckedIn,
            PartnerRegistrationStatusDto::Completed => Self::Completed,
        }
    }
}

/// Status satu pendaftaran klinik/lab dari sistem rekanan, dirujuk dengan kode check-in yang ditunjukkan pasien. Tanpa
/// `partner_id`: rekanan dari kredensial.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PartnerRegistrationStatusRequest {
    /// Kode check-in pasien: 8 karakter (angka dan huruf tanpa I, L, O, U), boleh huruf kecil dan boleh dengan tanda
    /// hubung di tengah seperti tampilan di aplikasi.
    #[schema(
        pattern = "^[0-9A-HJKMNP-TV-Za-hjkmnp-tv-z]{4}-?[0-9A-HJKMNP-TV-Za-hjkmnp-tv-z]{4}$",
        example = "7KQ2-MX4D"
    )]
    check_in_code: String,
    status: PartnerRegistrationStatusDto,
}

/// Pendaftaran sesudah pesan status (kiriman ulang dengan kunci yang sama mengembalikan isi yang sama). Tanpa data
/// pribadi penerima layanan dan tanpa harga.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerRegistrationStatusResultDto {
    /// Nomor pesanan Ruang Sehat.
    #[schema(example = "RS-270301-7KQ2MX")]
    order_number: String,
    /// Status pendaftaran terkini.
    #[schema(example = "checked_in")]
    status: String,
    /// `false` bila status yang dikirim sama dengan status yang sudah tercatat (tanpa perubahan).
    #[schema(example = true)]
    changed: bool,
    /// ID layanan di sistem rekanan.
    #[schema(example = "svc-umum")]
    service_external_id: String,
    /// ID slot di sistem rekanan.
    #[schema(example = "slot-20270301-0900")]
    slot_external_id: String,
    #[schema(format = DateTime, example = "2027-03-01T02:00:00Z")]
    scheduled_start_at: String,
    #[schema(format = DateTime, example = "2027-03-01T02:30:00Z")]
    scheduled_end_at: String,
    /// Zona waktu jadwal (IANA).
    #[schema(example = "Asia/Jakarta")]
    time_zone: String,
    /// Waktu pesan diterima (jam server).
    #[schema(format = DateTime, example = "2027-03-01T02:05:00Z")]
    received_at: String,
}

envelope_schema!(
    /// Hasil pesan status pendaftaran.
    PartnerRegistrationStatusResultEnvelope {
        data: PartnerRegistrationStatusResultDto
    }
);

/// Status pendaftaran klinik/lab dari sistem rekanan (US-404 AC1, AC2, AC4; US-1404 AC1, AC2): `checked_in` saat pasien
/// datang dan kode check-in dipindai atau dimasukkan, `completed` saat layanan selesai. Check-in hanya untuk
/// pendaftaran "Terkonfirmasi" dan hanya pada tanggal jadwal di zona waktu jadwal; selesai hanya setelah check-in.
/// Pendaftaran yang belum dikirim status selesai menjadi "Selesai" otomatis di akhir hari kalender rekanan. Status yang
/// sama dengan status tercatat dijawab `changed=false` tanpa perubahan. Kode yang tidak dikenal, termasuk kode pesanan
/// rekanan lain, dijawab sama (ADR-014 butir 3). Wajib `Idempotency-Key` (kunci disimpan 7 hari).
#[utoipa::path(
    post,
    path = "/partner/v1/registration-status",
    tag = "partner-registrations",
    operation_id = "partner_registration_status",
    security(("bearer" = [])),
    params(
        ("Idempotency-Key" = String, Header, description = "Kunci unik per pesan dari rekanan: 1-128 karakter ASCII terlihat. Dipakai ulang hanya untuk mengirim ulang pesan yang sama.")
    ),
    request_body(content = PartnerRegistrationStatusRequest, content_type = "application/json", description = "Maks. 524.288 byte."),
    responses(
        (status = 200, description = "Status tersimpan (atau kiriman ulang pesan yang sama, atau status sudah tercatat).", body = PartnerRegistrationStatusResultEnvelope, content_type = "application/json"),
        (status = 400, description = "1003: JSON tidak sah, Idempotency-Key tidak ada atau tidak sah, atau badan tidak terbaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "2001: token tidak sah, bukan realm integrasi, atau klien tidak aktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: Partner Integration API tidak diaktifkan di lingkungan ini.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3006: Idempotency-Key sudah dipakai dengan isi berbeda. 3223: check-in di luar tanggal jadwal. 3224: status pendaftaran tidak mengizinkan perubahan ini (belum dibayar, kedaluwarsa, dibatalkan, pasien tidak hadir, sudah selesai, atau selesai sebelum check-in).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan melebihi 524.288 byte.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "1004: Content-Type bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: isian tidak valid (kode check-in berbentuk salah atau tidak dikenal untuk rekanan ini, status tidak dikenal).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "1006: batas laju klien terlampaui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "9001: galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: layanan tidak tersedia; kirim ulang dengan kunci yang sama.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn registration_status(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    client: PartnerClient,
    request: Request,
) -> Response {
    const KIND: &str = "registration_status";
    let services = tri!(&state, cid, &client, KIND, services(&state));
    tri!(
        &state,
        cid,
        &client,
        KIND,
        rate_limit(services, &client, REGISTRATION_STATUS_ROUTE)
    );
    let inbound = tri!(
        &state,
        cid,
        &client,
        KIND,
        read_message(services, request).await
    );
    let req: PartnerRegistrationStatusRequest =
        tri!(&state, cid, &client, KIND, parse(&inbound.body));
    let code = tri!(
        &state,
        cid,
        &client,
        KIND,
        ordering::normalize_check_in_code(&req.check_in_code).ok_or_else(|| {
            GatewayError::Validation(vec![FieldError::new(
                "check_in_code",
                "invalid_format",
                "Kode check-in harus 8 karakter",
            )])
        })
    );
    let data = tri!(
        &state,
        cid,
        &client,
        KIND,
        service::record_registration_status(
            state.pool(),
            state.clock(),
            &client,
            Idempotency {
                key: &inbound.key,
                request_hash: inbound.hash,
            },
            &code,
            req.status.into(),
        )
        .await
    );
    accepted(&state, cid, &client, data).await
}
