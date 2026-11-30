//! Handler Audit Log (`/backoffice/v1`, KEPUTUSAN-120; US-1502), pola `corporate::http`. Setiap rute
//! berkebijakan Auditor atau Super Admin (`policy.rs`); token, status akun, sesi, dan sub-peran ditegakkan
//! middleware crate `authz` sebelum handler (sub-peran lain → `403`, realm lain → `401`, US-1502 AC3).
//! Ekspor CSV (US-1503) memakai kebijakan Auditor saja. Hanya metode GET: tidak ada rute ubah atau hapus audit log (US-1504 AC1; test
//! `audit_log_http.rs::there_is_no_way_to_change_or_delete_audit_events`). Handler hanya mengurai DTO,
//! memanggil satu fungsi use case, dan memetakan hasil ke envelope ADR-023. Teks galat pustaka tidak
//! pernah diteruskan.

use super::api::AuditLogReader;
use super::domain::RawFilter;
use super::dto::{
    AuditEventDetailDto, AuditEventDetailEnvelope, AuditEventListEnvelope, AuditEventSummaryDto,
    AuditExportAccessDto, AuditExportAccessEnvelope, AuditExportParams, AuditListParams,
    AuditSyncStatusDto, AuditSyncStatusEnvelope, DtoError,
};
use super::error::AuditLogError;
use super::{export, policy, service};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::ErrorEnvelope;
use crate::rate_limit::Verdict;
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS,
};
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::CorrelationId;
use observability::security;
use tokio::sync::OwnedSemaphorePermit;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::reader(), routes!(list))
        .routes(policy::reader(), routes!(detail))
        .routes(policy::reader(), routes!(sync_status))
        .routes(policy::exporter(), routes!(export_csv))
        .routes(policy::exporter(), routes!(export_access))
}

fn fail(state: &AppState, cid: CorrelationId, e: AuditLogError) -> Response {
    if let AuditLogError::Internal(what) = &e {
        tracing::error!(error = *what, "audit_log_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

/// Isi audit log (aktor, objek, subjek data, IP) tidak boleh disimpan cache mana pun.
fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn dto_error(_: DtoError) -> AuditLogError {
    AuditLogError::Internal("audit_log_dto")
}

/// Pembaca database audit; tidak dikonfigurasi = `503` (gagal tertutup).
fn reader(state: &AppState) -> Result<&AuditLogReader, AuditLogError> {
    state.audit_log().ok_or_else(|| {
        tracing::error!("audit_log_reader_not_configured");
        AuditLogError::Unavailable
    })
}

/// Batas laju per akun sebelum menyentuh database (review keamanan L-1); security log sekali per jendela.
fn limited(
    r: &AuditLogReader,
    p: &Principal,
    route: &str,
) -> Result<OwnedSemaphorePermit, AuditLogError> {
    if let Verdict::Limited { first } = r.check(p.account_id()) {
        if first {
            security::rate_limited(Some(p.account_id()), route);
        }
        return Err(AuditLogError::RateLimited);
    }
    // Paling banyak 2 query berjalan per akun (izin dilepas saat handler selesai); tanpa izin = 429.
    r.acquire(p.account_id()).ok_or(AuditLogError::RateLimited)
}

/// Daftar event audit, terbaru lebih dulu, berhalaman, dengan filter (US-1502 AC1).
#[utoipa::path(
    get,
    path = "/backoffice/v1/audit-events",
    tag = "audit-log",
    operation_id = "audit_events_list",
    security(("bearer" = [])),
    params(AuditListParams),
    responses(
        (status = 200, description = "Daftar event, terbaru lebih dulu.", body = AuditEventListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 403, description = "Akun bukan Auditor atau Super Admin.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 422, description = "Parameter tidak valid.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 429, description = "Terlalu banyak permintaan dari akun ini.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 503, description = "Database audit tidak tersedia.", body = ErrorEnvelope, content_type = "application/problem+json")
    )
)]
async fn list(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<AuditListParams>, QueryRejection>,
) -> Response {
    let Query(p) = match params {
        Ok(p) => p,
        Err(_) => {
            return fail(
                &state,
                cid,
                AuditLogError::Validation(vec![FieldError::new(
                    "$query",
                    "invalid_format",
                    "Parameter tidak valid",
                )]),
            );
        }
    };
    let raw = RawFilter {
        occurred_from: p.occurred_from,
        occurred_to: p.occurred_to,
        actor_account_id: p.actor_account_id,
        actor_role: p.actor_role,
        event_code: p.event_code,
        object_type: p.object_type,
        object_id: p.object_id,
        subject_id: p.subject_id,
        outcome: p.outcome.map(|o| o.as_str().to_string()),
        source_ip: p.source_ip,
    };
    let r = match reader(&state) {
        Ok(r) => r,
        Err(e) => return fail(&state, cid, e),
    };
    let _permit = match limited(r, &principal, "/backoffice/v1/audit-events") {
        Ok(p) => p,
        Err(e) => return fail(&state, cid, e),
    };
    match service::list(r, &raw, p.cursor.as_deref(), p.limit).await {
        Ok((items, meta)) => {
            match items
                .into_iter()
                .map(AuditEventSummaryDto::from_item)
                .collect::<Result<Vec<_>, _>>()
            {
                Ok(d) => no_store(
                    ApiSuccess(Success::ok(d).with_meta(meta).with_correlation_id(cid))
                        .into_response(),
                ),
                Err(e) => fail(&state, cid, dto_error(e)),
            }
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Detail satu event: semua field PRD §7.2 dengan nilai termasking sesuai §7.3 (US-1502 AC2).
#[utoipa::path(
    get,
    path = "/backoffice/v1/audit-events/{event_id}",
    tag = "audit-log",
    operation_id = "audit_events_get",
    security(("bearer" = [])),
    params(("event_id" = String, Path, description = "ID event (UUID).")),
    responses(
        (status = 200, description = "Detail event.", body = AuditEventDetailEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 403, description = "Akun bukan Auditor atau Super Admin.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 404, description = "Event tidak ada.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 429, description = "Terlalu banyak permintaan dari akun ini.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 503, description = "Database audit tidak tersedia.", body = ErrorEnvelope, content_type = "application/problem+json")
    )
)]
async fn detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = match reader(&state) {
        Ok(r) => r,
        Err(e) => return fail(&state, cid, e),
    };
    let _permit = match limited(r, &principal, "/backoffice/v1/audit-events/{event_id}") {
        Ok(p) => p,
        Err(e) => return fail(&state, cid, e),
    };
    let out = service::detail(r, &raw)
        .await
        .and_then(|s| AuditEventDetailDto::from_stored(s).map_err(dto_error));
    match out {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Waktu event terakhir yang sudah tersinkron ke database audit (ADR-009, Konsekuensi).
#[utoipa::path(
    get,
    path = "/backoffice/v1/audit-sync-status",
    tag = "audit-log",
    operation_id = "audit_sync_status",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Waktu tersimpan event terakhir.", body = AuditSyncStatusEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 403, description = "Akun bukan Auditor atau Super Admin.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 429, description = "Terlalu banyak permintaan dari akun ini.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 503, description = "Database audit tidak tersedia.", body = ErrorEnvelope, content_type = "application/problem+json")
    )
)]
async fn sync_status(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = match reader(&state) {
        Ok(r) => r,
        Err(e) => return fail(&state, cid, e),
    };
    let _permit = match limited(r, &principal, "/backoffice/v1/audit-sync-status") {
        Ok(p) => p,
        Err(e) => return fail(&state, cid, e),
    };
    let out = service::last_recorded_at(r)
        .await
        .and_then(|t| AuditSyncStatusDto::new(t).map_err(dto_error));
    match out {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

fn raw_of(p: AuditExportParams) -> RawFilter {
    RawFilter {
        occurred_from: p.occurred_from,
        occurred_to: p.occurred_to,
        actor_account_id: p.actor_account_id,
        actor_role: p.actor_role,
        event_code: p.event_code,
        object_type: p.object_type,
        object_id: p.object_id,
        subject_id: p.subject_id,
        outcome: p.outcome.map(|o| o.as_str().to_string()),
        source_ip: p.source_ip,
    }
}

/// Ekspor CSV hasil filter, khusus Auditor (US-1503 AC1, AC2). Event E-12 dicatat sebelum berkas dikirim.
#[utoipa::path(
    get,
    path = "/backoffice/v1/audit-export",
    tag = "audit-log",
    operation_id = "audit_export_csv",
    security(("bearer" = [])),
    params(AuditExportParams),
    responses(
        (status = 200, description = "Berkas CSV hasil filter dengan masking PRD §7.3 (lampiran, tanpa cache).", body = String, content_type = "text/csv"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 403, description = "Akun bukan Auditor (termasuk Super Admin).", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 422, description = "Parameter tidak valid, atau hasil melebihi batas baris ekspor (persempit filter).", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 429, description = "Terlalu banyak permintaan dari akun ini, atau batas ekspor bersamaan terlampaui.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 500, description = "Galat internal, termasuk event E-12 gagal dicatat (tidak ada berkas).", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 503, description = "Database audit tidak tersedia.", body = ErrorEnvelope, content_type = "application/problem+json")
    )
)]
async fn export_csv(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<AuditExportParams>, QueryRejection>,
) -> Response {
    let Query(p) = match params {
        Ok(p) => p,
        Err(_) => {
            return fail(
                &state,
                cid,
                AuditLogError::Validation(vec![FieldError::new(
                    "$query",
                    "invalid_format",
                    "Parameter tidak valid",
                )]),
            );
        }
    };
    let raw = raw_of(p);
    let r = match reader(&state) {
        Ok(r) => r,
        Err(e) => return fail(&state, cid, e),
    };
    let _permit = match limited(r, &principal, "/backoffice/v1/audit-export") {
        Ok(p) => p,
        Err(e) => return fail(&state, cid, e),
    };
    // Batas ekspor global, terpisah dari jalur daftar: penuh = 429.
    let Some(_export_slot) = r.acquire_export() else {
        return fail(&state, cid, AuditLogError::RateLimited);
    };
    match export::run(r, state.pool(), state.clock(), &principal, &raw).await {
        Ok(file) => {
            let mut resp = Response::new(axum::body::Body::from(file.body));
            let h = resp.headers_mut();
            h.insert(
                CONTENT_TYPE,
                HeaderValue::from_static("text/csv; charset=utf-8"),
            );
            // Nama berkas hanya digit dan huruf dari jam server; gagal membentuk header = galat, bukan berkas tanpa nama.
            let Ok(disposition) =
                HeaderValue::from_str(&format!("attachment; filename=\"{}\"", file.filename))
            else {
                return fail(&state, cid, AuditLogError::Internal("export_header"));
            };
            h.insert(CONTENT_DISPOSITION, disposition);
            h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
            no_store(resp)
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Apakah akun pemanggil boleh mengekspor (hanya Auditor; selain itu `403` dari kebijakan). Untuk UI.
#[utoipa::path(
    get,
    path = "/backoffice/v1/audit-export/access",
    tag = "audit-log",
    operation_id = "audit_export_access",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Akun boleh mengekspor.", body = AuditExportAccessEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 403, description = "Akun bukan Auditor (termasuk Super Admin).", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 429, description = "Terlalu banyak permintaan dari akun ini.", body = ErrorEnvelope, content_type = "application/problem+json"),
        (status = 503, description = "Database audit tidak tersedia.", body = ErrorEnvelope, content_type = "application/problem+json")
    )
)]
async fn export_access(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = match reader(&state) {
        Ok(r) => r,
        Err(e) => return fail(&state, cid, e),
    };
    let _permit = match limited(r, &principal, "/backoffice/v1/audit-export/access") {
        Ok(p) => p,
        Err(e) => return fail(&state, cid, e),
    };
    no_store(
        ApiSuccess(Success::ok(AuditExportAccessDto { allowed: true }).with_correlation_id(cid))
            .into_response(),
    )
}
