//! Handler perangkat dan sesi aktif pasien (`/patient/v1`, US-110 bagian pasien). Semua rute berkebijakan akun pasien
//! realm `pasien` (token, status akun, dan sesi ditegakkan middleware `authz`); handler memanggil satu use case
//! [`super::session_list`] dan memetakan hasil ke envelope ADR-034.

use super::error::SessionError;
use super::policy;
use super::session_list::{
    self as use_case, SessionAction, SessionApp, SessionChannel, SessionDeps, SessionListState,
    SessionListView, SessionView,
};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess, ClientAddr};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use envelope::Success;
use foundation::{CorrelationId, Uuid};
use serde::Serialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use utoipa_axum::routes;

const LISTS_ROUTE: &str = "/patient/v1/session-lists";
const END_ROUTE: &str = "/patient/v1/sessions/{session_id}";
const END_OTHERS_ROUTE: &str = "/patient/v1/sessions/end-others";

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::patient(), routes!(session_list_create))
        .routes(policy::patient(), routes!(session_list_get))
        .routes(policy::patient(), routes!(session_end))
        .routes(policy::patient(), routes!(other_sessions_end))
}

/// Keadaan daftar sesi.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum SessionListStateDto {
    /// Daftar sedang dibuat; tanya lagi sebentar (mis. 1 detik).
    Pending,
    /// Daftar siap.
    Ready,
    /// Daftar lebih dari 2 menit; minta daftar baru (`POST /patient/v1/session-lists`).
    Expired,
    /// Daftar gagal dibuat; minta daftar baru.
    Failed,
}

impl From<SessionListState> for SessionListStateDto {
    fn from(s: SessionListState) -> Self {
        match s {
            SessionListState::Pending => Self::Pending,
            SessionListState::Ready => Self::Ready,
            SessionListState::Expired => Self::Expired,
            SessionListState::Failed => Self::Failed,
        }
    }
}

/// Aplikasi pemakai sesi.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum SessionAppDto {
    /// Aplikasi pasien.
    PatientApp,
    /// Klien lain atau tidak tercatat.
    Other,
}

/// Satu sesi aktif (US-110 AC1). Nama perangkat belum tersedia (representasi sesi Keycloak tidak memuatnya,
/// KEPUTUSAN-205).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct SessionDto {
    /// ID sesi; dipakai untuk mengakhiri sesi itu.
    #[schema(example = "0b6f1a8e-3c1d-4d7e-9a55-2c8f1e0d9b11")]
    session_id: String,
    /// Aplikasi pemakai sesi.
    #[schema(example = "patient_app")]
    app: SessionAppDto,
    /// Alamat IP seperti dicatat server autentikasi saat sesi dibuat; `null` bila tidak tercatat.
    #[schema(example = "203.0.113.9", nullable)]
    ip_address: Option<String>,
    /// Waktu mulai (RFC 3339, UTC; tampilkan menurut AB-40-AB-42).
    #[schema(format = DateTime, nullable)]
    started_at: Option<String>,
    /// Waktu terakhir aktif (RFC 3339, UTC).
    #[schema(format = DateTime, nullable)]
    last_active_at: Option<String>,
    /// `true` untuk sesi yang sedang dipakai ("Sesi ini"); sesi ini diakhiri lewat keluar, bukan endpoint akhiri sesi.
    is_current: bool,
}

/// Daftar sesi aktif akun pemanggil.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct SessionListDto {
    /// ID daftar.
    #[schema(example = "01a2008d-7400-7000-8000-0000000000e2")]
    session_list_id: String,
    /// Keadaan daftar.
    state: SessionListStateDto,
    /// Sesi aktif, urut terakhir aktif terbaru; kosong kecuali `ready`.
    sessions: Vec<SessionDto>,
}

fn ts(t: Option<OffsetDateTime>) -> Result<Option<String>, SessionError> {
    t.map(|t| t.format(&Rfc3339))
        .transpose()
        .map_err(|_| SessionError::Unavailable)
}

impl SessionDto {
    fn from_view(v: SessionView) -> Result<Self, SessionError> {
        Ok(Self {
            started_at: ts(v.started_at)?,
            last_active_at: ts(v.last_active_at)?,
            session_id: v.session_id,
            app: match v.app {
                SessionApp::PatientApp => SessionAppDto::PatientApp,
                // Sesi Back Office tidak mungkin ada di realm `pasien`; kontrak pasien tidak berubah.
                SessionApp::Backoffice | SessionApp::Other => SessionAppDto::Other,
            },
            ip_address: v.ip_address,
            is_current: v.is_current,
        })
    }
}

impl SessionListDto {
    fn from_view(v: SessionListView) -> Result<Self, SessionError> {
        Ok(Self {
            session_list_id: v.session_list_id.hyphenated().to_string(),
            state: v.state.into(),
            sessions: v
                .sessions
                .into_iter()
                .map(SessionDto::from_view)
                .collect::<Result<_, _>>()?,
        })
    }
}

/// Pengakhiran sesi diterima.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct SessionEndAcceptedDto {
    /// Jumlah sesi yang langsung ditolak API sejak jawaban ini (sesi pada daftar terakhir); sesi itu juga diakhiri di
    /// server autentikasi di latar belakang.
    #[schema(example = 1, minimum = 0)]
    ended_sessions: usize,
}

envelope_schema!(
    /// Bentuk dokumentasi respons daftar sesi (200 dan 202).
    SessionListEnvelope {
        data: SessionListDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons permintaan daftar sesi diterima (202).
    SessionListAcceptedEnvelope {
        data: SessionListDto,
        accepted
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons pengakhiran sesi diterima (202).
    SessionEndAcceptedEnvelope {
        data: SessionEndAcceptedDto,
        accepted
    }
);

fn fail(state: &AppState, cid: CorrelationId, e: SessionError) -> Response {
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

fn deps<'a>(state: &'a AppState, cid: CorrelationId, addr: &ClientAddr) -> SessionDeps<'a> {
    SessionDeps {
        channel: SessionChannel::Patient,
        pool: state.pool(),
        clock: state.clock(),
        correlation_id: cid,
        client_ip: addr.0,
        revocations: state.session_revocations(),
    }
}

/// Meminta daftar sesi aktif akun pemanggil (US-110 AC1). Daftar dibuat di latar belakang dari server autentikasi:
/// jawaban `202` memuat `session_list_id` berkeadaan `pending`; tanyakan `GET /patient/v1/session-lists/{id}` sampai
/// `ready`. Permintaan ulang saat daftar sebelumnya masih dibuat memakai daftar yang sama. Paling banyak 10 permintaan
/// per akun per menit (`429` `1006`).
#[utoipa::path(
    post,
    path = "/patient/v1/session-lists",
    tag = "session",
    operation_id = "session_list_create",
    security(("bearer" = [])),
    responses(
        (status = 202, description = "Diterima: daftar sedang dibuat (`pending`).", body = SessionListAcceptedEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Lebih dari 10 permintaan per menit untuk akun ini (1006); coba lagi sebentar lagi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia; coba lagi.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn session_list_create(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    addr: ClientAddr,
) -> Response {
    if let Err(e) = state
        .session_limits()
        .check(SessionAction::List, &principal, LISTS_ROUTE)
    {
        return fail(&state, cid, e);
    }
    match use_case::request_session_list(&deps(&state, cid, &addr), &principal).await {
        Ok(id) => ApiSuccess(
            Success::accepted(SessionListDto {
                session_list_id: id.hyphenated().to_string(),
                state: SessionListStateDto::Pending,
                sessions: Vec::new(),
            })
            .with_correlation_id(cid),
        )
        .into_response(),
        Err(e) => fail(&state, cid, e),
    }
}

/// Keadaan dan isi daftar sesi (US-110 AC1): nama aplikasi, alamat IP, waktu mulai, terakhir aktif, dan penanda "Sesi
/// ini". Daftar milik akun lain atau tidak ada dijawab `404` `3001` (KU-03).
#[utoipa::path(
    get,
    path = "/patient/v1/session-lists/{session_list_id}",
    tag = "session",
    operation_id = "session_list_get",
    security(("bearer" = [])),
    params(("session_list_id" = String, Path, description = "ID daftar (UUID) dari `POST /patient/v1/session-lists`.")),
    responses(
        (status = 200, description = "Keadaan daftar; sesi hanya untuk `ready`.", body = SessionListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Daftar tidak ada atau bukan milik akun ini (3001).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn session_list_get(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    addr: ClientAddr,
    Path(raw): Path<String>,
) -> Response {
    let Ok(id) = Uuid::parse_str(&raw) else {
        return fail(&state, cid, SessionError::NotFound);
    };
    let r = use_case::session_list(&deps(&state, cid, &addr), &principal, id)
        .await
        .and_then(SessionListDto::from_view);
    match r {
        Ok(d) => ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response(),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengakhiri satu sesi lain milik akun pemanggil (US-110 AC2, AC5, AC8). Menuntut autentikasi dalam 5 menit terakhir
/// (`401` `2008`: masuk ulang `max_age=0` lalu kirim ulang). Sesi harus ada di daftar sesi akun ini yang dibuat dalam 10
/// menit terakhir; selain itu `404` `3001` tanpa efek (sesi akun lain tidak berubah). Diterima = setiap permintaan
/// berikutnya dengan token sesi itu ditolak `401` `2001`, dan sesi diakhiri di server autentikasi di latar belakang.
/// "Sesi ini" tidak dapat diakhiri di sini (`422`); pakai keluar. Paling banyak 10 pengakhiran per akun per menit,
/// dihitung bersama dengan mengakhiri semua sesi lain (`429` `1006`, diperiksa lebih dulu).
#[utoipa::path(
    delete,
    path = "/patient/v1/sessions/{session_id}",
    tag = "session",
    operation_id = "session_end",
    security(("bearer" = [])),
    params(("session_id" = String, Path, description = "ID sesi dari daftar sesi.")),
    responses(
        (status = 202, description = "Diterima: sesi diakhiri.", body = SessionEndAcceptedEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun nonaktif, atau autentikasi terakhir lebih dari 5 menit lalu (2008: masuk ulang lalu kirim ulang).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Sesi tidak ada di daftar sesi akun ini 10 menit terakhir, atau milik akun lain (3001).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Sesi yang sedang dipakai (1001, field `session_id`, kode `current_session`): pakai keluar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Lebih dari 10 pengakhiran sesi per menit untuk akun ini, satu sesi dan semua sesi lain dihitung bersama (1006); coba lagi sebentar lagi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia; coba lagi.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn session_end(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    addr: ClientAddr,
    Path(raw): Path<String>,
) -> Response {
    if let Err(e) = state
        .session_limits()
        .check(SessionAction::End, &principal, END_ROUTE)
    {
        return fail(&state, cid, e);
    }
    match use_case::end_session(&deps(&state, cid, &addr), &principal, &raw).await {
        Ok(()) => accepted(cid, 1),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengakhiri semua sesi lain milik akun pemanggil; "Sesi ini" tetap berjalan (US-110 AC3, AC8). Menuntut autentikasi
/// dalam 5 menit terakhir (`401` `2008`). Sesi pada daftar sesi 10 menit terakhir langsung ditolak API; semua sesi lain
/// di server autentikasi (termasuk yang belum ada di daftar) diakhiri di latar belakang. Anggaran batas laju sama dengan
/// mengakhiri satu sesi (`429` `1006`).
#[utoipa::path(
    post,
    path = "/patient/v1/sessions/end-others",
    tag = "session",
    operation_id = "other_sessions_end",
    security(("bearer" = [])),
    responses(
        (status = 202, description = "Diterima: sesi lain diakhiri.", body = SessionEndAcceptedEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun nonaktif, atau autentikasi terakhir lebih dari 5 menit lalu (2008: masuk ulang lalu kirim ulang).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Lebih dari 10 pengakhiran sesi per menit untuk akun ini, satu sesi dan semua sesi lain dihitung bersama (1006); coba lagi sebentar lagi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia; coba lagi.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn other_sessions_end(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    addr: ClientAddr,
) -> Response {
    if let Err(e) = state
        .session_limits()
        .check(SessionAction::End, &principal, END_OTHERS_ROUTE)
    {
        return fail(&state, cid, e);
    }
    match use_case::end_other_sessions(&deps(&state, cid, &addr), &principal).await {
        Ok(n) => accepted(cid, n),
        Err(e) => fail(&state, cid, e),
    }
}

fn accepted(cid: CorrelationId, ended_sessions: usize) -> Response {
    ApiSuccess(Success::accepted(SessionEndAcceptedDto { ended_sessions }).with_correlation_id(cid))
        .into_response()
}
