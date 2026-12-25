//! Handler perangkat dan sesi aktif admin Ruang Sehat (`/backoffice/v1/me/session-lists`, `/backoffice/v1/me/sessions`;
//! US-110 bagian Back Office, realm `admin`). Semua rute berkebijakan admin Ruang Sehat dengan sub-peran apa pun
//! ([`policy::own_sessions_admin`]) tanpa syarat aplikasi Back Office (`AdminAppScope::Session`, tabel
//! `backoffice_apps`): yang dikelola hanya sesi akun pemanggil sendiri. Token realm lain, tanpa token, sesi dicabut, atau
//! akun nonaktif ditolak `401` oleh middleware `authz`. Handler memanggil use case bersama [`super::session_list`]
//! dengan kanal [`SessionChannel::Backoffice`] (niat worker realm `admin`, audit sumber `backoffice`, aktor `rs_admin`
//! beserta sub-perannya) dan memetakan hasil ke envelope ADR-034. Kode respons sama dengan bagian pasien.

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
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::Success;
use foundation::{CorrelationId, Uuid};
use serde::Serialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use utoipa_axum::routes;

const LISTS_ROUTE: &str = "/backoffice/v1/me/session-lists";
const END_ROUTE: &str = "/backoffice/v1/me/sessions/{session_id}";
const END_OTHERS_ROUTE: &str = "/backoffice/v1/me/sessions/end-others";

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(
            policy::own_sessions_admin(),
            routes!(admin_session_list_create),
        )
        .routes(
            policy::own_sessions_admin(),
            routes!(admin_session_list_get),
        )
        .routes(policy::own_sessions_admin(), routes!(admin_session_end))
        .routes(
            policy::own_sessions_admin(),
            routes!(admin_other_sessions_end),
        )
}

/// Keadaan daftar sesi.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum AdminSessionListStateDto {
    /// Daftar sedang dibuat; tanya lagi sebentar (mis. 1 detik).
    Pending,
    /// Daftar siap.
    Ready,
    /// Daftar lebih dari 2 menit; minta daftar baru (`POST /backoffice/v1/me/session-lists`).
    Expired,
    /// Daftar gagal dibuat; minta daftar baru.
    Failed,
}

impl From<SessionListState> for AdminSessionListStateDto {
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
pub(super) enum AdminSessionAppDto {
    /// Back Office.
    Backoffice,
    /// Klien lain atau tidak tercatat.
    Other,
}

/// Satu sesi aktif akun admin pemanggil (US-110 AC1). Nama perangkat belum tersedia (representasi sesi Keycloak tidak
/// memuatnya, KEPUTUSAN-205).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AdminSessionDto {
    /// ID sesi; dipakai untuk mengakhiri sesi itu.
    #[schema(example = "0b6f1a8e-3c1d-4d7e-9a55-2c8f1e0d9b11")]
    session_id: String,
    /// Aplikasi pemakai sesi.
    #[schema(example = "backoffice")]
    app: AdminSessionAppDto,
    /// Alamat IP seperti dicatat server autentikasi saat sesi dibuat; `null` bila tidak tercatat.
    #[schema(example = "203.0.113.9", nullable)]
    ip_address: Option<String>,
    /// Waktu mulai (RFC 3339, UTC; tampilkan dalam WIB).
    #[schema(format = DateTime, nullable)]
    started_at: Option<String>,
    /// Waktu terakhir aktif (RFC 3339, UTC).
    #[schema(format = DateTime, nullable)]
    last_active_at: Option<String>,
    /// `true` untuk sesi yang sedang dipakai ("Sesi ini"); sesi ini diakhiri lewat keluar, bukan endpoint akhiri sesi.
    is_current: bool,
}

/// Daftar sesi aktif akun admin pemanggil.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AdminSessionListDto {
    /// ID daftar.
    #[schema(example = "01a2008d-7400-7000-8000-0000000000e2")]
    session_list_id: String,
    /// Keadaan daftar.
    state: AdminSessionListStateDto,
    /// Sesi aktif, urut terakhir aktif terbaru; kosong kecuali `ready`.
    sessions: Vec<AdminSessionDto>,
}

fn ts(t: Option<OffsetDateTime>) -> Result<Option<String>, SessionError> {
    t.map(|t| t.format(&Rfc3339))
        .transpose()
        .map_err(|_| SessionError::Unavailable)
}

impl AdminSessionDto {
    fn from_view(v: SessionView) -> Result<Self, SessionError> {
        Ok(Self {
            started_at: ts(v.started_at)?,
            last_active_at: ts(v.last_active_at)?,
            session_id: v.session_id,
            app: match v.app {
                SessionApp::Backoffice => AdminSessionAppDto::Backoffice,
                // Klien aplikasi pasien tidak ada di realm `admin`.
                SessionApp::PatientApp | SessionApp::Other => AdminSessionAppDto::Other,
            },
            ip_address: v.ip_address,
            is_current: v.is_current,
        })
    }
}

impl AdminSessionListDto {
    fn from_view(v: SessionListView) -> Result<Self, SessionError> {
        Ok(Self {
            session_list_id: v.session_list_id.hyphenated().to_string(),
            state: v.state.into(),
            sessions: v
                .sessions
                .into_iter()
                .map(AdminSessionDto::from_view)
                .collect::<Result<_, _>>()?,
        })
    }
}

/// Pengakhiran sesi diterima.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AdminSessionEndAcceptedDto {
    /// Jumlah sesi yang langsung ditolak API sejak jawaban ini (sesi pada daftar terakhir); sesi itu juga diakhiri di
    /// server autentikasi di latar belakang.
    #[schema(example = 1, minimum = 0)]
    ended_sessions: usize,
}

envelope_schema!(
    /// Bentuk dokumentasi respons daftar sesi admin (200).
    AdminSessionListEnvelope {
        data: AdminSessionListDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons permintaan daftar sesi admin diterima (202).
    AdminSessionListAcceptedEnvelope {
        data: AdminSessionListDto,
        accepted
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons pengakhiran sesi admin diterima (202).
    AdminSessionEndAcceptedEnvelope {
        data: AdminSessionEndAcceptedDto,
        accepted
    }
);

fn fail(state: &AppState, cid: CorrelationId, e: SessionError) -> Response {
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

/// Daftar sesi memuat alamat IP (data pribadi): tidak disimpan cache perantara maupun browser.
fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn deps<'a>(state: &'a AppState, cid: CorrelationId, addr: &ClientAddr) -> SessionDeps<'a> {
    SessionDeps {
        channel: SessionChannel::Backoffice,
        pool: state.pool(),
        clock: state.clock(),
        correlation_id: cid,
        client_ip: addr.0,
        revocations: state.session_revocations(),
    }
}

/// Meminta daftar sesi aktif akun admin pemanggil (US-110 AC1). Daftar dibuat di latar belakang dari server
/// autentikasi: jawaban `202` memuat `session_list_id` berkeadaan `pending`; tanyakan
/// `GET /backoffice/v1/me/session-lists/{id}` sampai `ready`. Permintaan ulang saat daftar sebelumnya masih dibuat
/// memakai daftar yang sama. Paling banyak 10 permintaan per akun per menit (`429` `1006`).
#[utoipa::path(
    post,
    path = "/backoffice/v1/me/session-lists",
    tag = "session",
    operation_id = "admin_session_list_create",
    security(("bearer" = [])),
    responses(
        (status = 202, description = "Diterima: daftar sedang dibuat (`pending`).", body = AdminSessionListAcceptedEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau dari realm lain, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun bukan admin Ruang Sehat atau tidak memegang sub-peran apa pun.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Lebih dari 10 permintaan per menit untuk akun ini (1006); coba lagi sebentar lagi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia; coba lagi.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn admin_session_list_create(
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
        Ok(id) => no_store(
            ApiSuccess(
                Success::accepted(AdminSessionListDto {
                    session_list_id: id.hyphenated().to_string(),
                    state: AdminSessionListStateDto::Pending,
                    sessions: Vec::new(),
                })
                .with_correlation_id(cid),
            )
            .into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// Keadaan dan isi daftar sesi akun admin pemanggil (US-110 AC1): aplikasi, alamat IP, waktu mulai, terakhir aktif, dan
/// penanda "Sesi ini". Daftar milik akun lain atau tidak ada dijawab `404` `3001` (KU-03).
#[utoipa::path(
    get,
    path = "/backoffice/v1/me/session-lists/{session_list_id}",
    tag = "session",
    operation_id = "admin_session_list_get",
    security(("bearer" = [])),
    params(("session_list_id" = String, Path, description = "ID daftar (UUID) dari `POST /backoffice/v1/me/session-lists`.")),
    responses(
        (status = 200, description = "Keadaan daftar; sesi hanya untuk `ready`.", body = AdminSessionListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau dari realm lain, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun bukan admin Ruang Sehat atau tidak memegang sub-peran apa pun.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Daftar tidak ada atau bukan milik akun ini (3001).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn admin_session_list_get(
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
        .and_then(AdminSessionListDto::from_view);
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengakhiri satu sesi lain milik akun admin pemanggil (US-110 AC2, AC5, AC8). Menuntut autentikasi dalam 5 menit
/// terakhir (`401` `2008`: masuk ulang lewat `/auth/login?reauth=1` lalu kirim ulang). Sesi harus ada di daftar sesi
/// akun ini yang dibuat dalam 10 menit terakhir; selain itu `404` `3001` tanpa efek (sesi akun lain tidak berubah).
/// Diterima = setiap permintaan berikutnya dengan token sesi itu ditolak `401` `2001`, dan sesi diakhiri di server
/// autentikasi di latar belakang. "Sesi ini" tidak dapat diakhiri di sini (`422`); pakai keluar. Paling banyak 10
/// pengakhiran per akun per menit, dihitung bersama dengan mengakhiri semua sesi lain (`429` `1006`, diperiksa lebih
/// dulu).
#[utoipa::path(
    delete,
    path = "/backoffice/v1/me/sessions/{session_id}",
    tag = "session",
    operation_id = "admin_session_end",
    security(("bearer" = [])),
    params(("session_id" = String, Path, description = "ID sesi dari daftar sesi.")),
    responses(
        (status = 202, description = "Diterima: sesi diakhiri.", body = AdminSessionEndAcceptedEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau dari realm lain, sesi dicabut, akun nonaktif, atau autentikasi terakhir lebih dari 5 menit lalu (2008: masuk ulang lalu kirim ulang).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun bukan admin Ruang Sehat atau tidak memegang sub-peran apa pun.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Sesi tidak ada di daftar sesi akun ini 10 menit terakhir, atau milik akun lain (3001).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Sesi yang sedang dipakai (1001, field `session_id`, kode `current_session`): pakai keluar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Lebih dari 10 pengakhiran sesi per menit untuk akun ini, satu sesi dan semua sesi lain dihitung bersama (1006); coba lagi sebentar lagi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia; coba lagi.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn admin_session_end(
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

/// Mengakhiri semua sesi lain milik akun admin pemanggil; "Sesi ini" tetap berjalan (US-110 AC3, AC8). Menuntut
/// autentikasi dalam 5 menit terakhir (`401` `2008`). Sesi pada daftar sesi 10 menit terakhir langsung ditolak API;
/// semua sesi lain di server autentikasi (termasuk yang belum ada di daftar) diakhiri di latar belakang. Anggaran batas
/// laju sama dengan mengakhiri satu sesi (`429` `1006`).
#[utoipa::path(
    post,
    path = "/backoffice/v1/me/sessions/end-others",
    tag = "session",
    operation_id = "admin_other_sessions_end",
    security(("bearer" = [])),
    responses(
        (status = 202, description = "Diterima: sesi lain diakhiri.", body = AdminSessionEndAcceptedEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau dari realm lain, sesi dicabut, akun nonaktif, atau autentikasi terakhir lebih dari 5 menit lalu (2008: masuk ulang lalu kirim ulang).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun bukan admin Ruang Sehat atau tidak memegang sub-peran apa pun.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Lebih dari 10 pengakhiran sesi per menit untuk akun ini, satu sesi dan semua sesi lain dihitung bersama (1006); coba lagi sebentar lagi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia; coba lagi.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn admin_other_sessions_end(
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
    no_store(
        ApiSuccess(
            Success::accepted(AdminSessionEndAcceptedDto { ended_sessions })
                .with_correlation_id(cid),
        )
        .into_response(),
    )
}
