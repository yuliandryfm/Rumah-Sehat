//! Handler impor peserta untuk HR (CR-051 P5, US-1907): `POST /v1/corporate/participant-import-previews` (pratinjau,
//! tanpa penyimpanan) dan `POST /v1/corporate/participant-imports` (konfirmasi). Badan = berkas CSV atau XLSX apa adanya
//! (`Content-Type: text/csv` atau jenis media XLSX; jenis dikenali dari isi; paling besar 2.097.152 byte, PB-23);
//! parameter di query. Kebijakan
//! `policy::hr_participants` (HR perusahaan Aktif). Urutan pemeriksaan: jenis media (`415`), batas laju per akun (`429`,
//! TD-589), parameter (`422`), grup
//! tujuan milik perusahaan (`404`, AC14), baru badan dibaca dan diurai. Semua respons `no-store`. Kedua rute terdaftar
//! di harness isolasi `tests/corporate_isolation.rs` (H-18).

use super::http::{fail, no_store, ok};
use super::import_domain::MAX_FILE_BYTES;
use super::import_dto::{
    CorporateParticipantImportConfirmParams, CorporateParticipantImportCreatedEnvelope,
    CorporateParticipantImportDto, CorporateParticipantImportEnvelope,
    CorporateParticipantImportPreviewDto, CorporateParticipantImportPreviewEnvelope,
    CorporateParticipantImportPreviewParams,
};
use super::import_service::{self, CONFIRM_ROUTE, ConfirmInput, ConfirmOutcome, PREVIEW_ROUTE};
use crate::app::AppState;
use crate::http_support::ApiSuccess;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::ErrorEnvelope;
use authz::{CorporateScope, PolicyRouter};
use axum::Extension;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::CorrelationId;
use utoipa_axum::router::UtoipaMethodRouterExt as _;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(
            policy::hr_participants(),
            routes!(preview_participant_import).layer(DefaultBodyLimit::max(MAX_FILE_BYTES)),
        )
        .routes(
            policy::hr_participants(),
            routes!(confirm_participant_import).layer(DefaultBodyLimit::max(MAX_FILE_BYTES)),
        )
}

/// Jenis media XLSX (IANA, `application/vnd.openxmlformats-officedocument.spreadsheetml.sheet`).
const XLSX_MEDIA_TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

/// Badan harus `text/csv` atau XLSX (parameter seperti `charset` boleh). Label ini hanya gerbang; jenis berkas yang
/// dipakai ditentukan dari isi oleh pengurai (CSV berlabel XLSX tetap diurai sebagai CSV, dan sebaliknya).
fn require_supported_media(headers: &HeaderMap) -> Result<(), CorporateError> {
    let ok = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        .is_some_and(|m| {
            m.eq_ignore_ascii_case("text/csv") || m.eq_ignore_ascii_case(XLSX_MEDIA_TYPE)
        });
    if ok {
        Ok(())
    } else {
        Err(CorporateError::UnsupportedMediaType)
    }
}

fn query_error(_: QueryRejection) -> CorporateError {
    CorporateError::Validation(vec![FieldError::new(
        "$query",
        "invalid_format",
        "Parameter tidak valid",
    )])
}

fn body_error(e: &BytesRejection) -> CorporateError {
    if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
        CorporateError::PayloadTooLarge
    } else {
        CorporateError::BadRequest
    }
}

/// Pratinjau impor peserta dari berkas CSV (US-1907 AC1, AC3-AC6, AC10, AC12, AC14, AC15). Tidak ada data yang
/// disimpan; kirim berkas yang sama bersama `preview_version` untuk mengonfirmasi.
#[utoipa::path(
    post,
    path = "/v1/corporate/participant-import-previews",
    tag = "corporate-participants",
    operation_id = "corporate_participant_import_preview",
    security(("bearer" = [])),
    params(CorporateParticipantImportPreviewParams),
    request_body(description = "Berkas CSV UTF-8 (boleh dengan BOM, pemisah koma atau titik koma) atau Excel .xlsx (lembar pertama; rumus dibaca sebagai nilai tersimpan; tanpa makro). Baris pertama header `nama`, `email`, `nomor_hp`, `tanggal_lahir` (`YYYY-MM-DD`, atau sel tanggal Excel), `nomor_induk_karyawan` (opsional). Paling banyak 2.000 baris dan 2.097.152 byte; jenis berkas dikenali dari isi.", content(
        (String = "text/csv"),
        ("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet")
    )),
    responses(
        (status = 200, description = "Pratinjau per baris; tidak ada yang tersimpan.", body = CorporateParticipantImportPreviewEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Grup tujuan tidak ditemukan, sudah dihapus, atau milik perusahaan lain; berkas tidak diproses.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Berkas melebihi 2.097.152 byte (PB-23).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan `text/csv` atau XLSX, atau isi berkas berupa dokumen Office lama (.xls), Excel terkunci password, atau ZIP yang bukan buku kerja XLSX (mis. .xlsb, .ods).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid, atau seluruh berkas ditolak (isian `file`: bukan UTF-8, rusak, Excel rusak atau bermakro, isi Excel terlalu besar setelah dibuka, DTD, header tidak dikenali, tanpa baris, lebih dari 2.000 baris).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "1006: terlalu banyak pratinjau dan konfirmasi impor dari akun ini (30 per menit, dihitung bersama).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn preview_participant_import(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    headers: HeaderMap,
    params: Result<Query<CorporateParticipantImportPreviewParams>, QueryRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let r = async {
        require_supported_media(&headers)?;
        import_service::check_rate(state.participant_import_limit(), &scope, PREVIEW_ROUTE)?;
        let Query(p) = params.map_err(query_error)?;
        let bytes = match body {
            Ok(b) => b,
            Err(e) => {
                // Grup tetap diperiksa lebih dulu (AC14): grup perusahaan lain selalu `404`.
                import_service::check_group_only(
                    state.pool(),
                    &scope,
                    PREVIEW_ROUTE,
                    p.participant_group_id.as_deref(),
                )
                .await?;
                return Err(body_error(&e));
            }
        };
        let v = import_service::preview(
            state.pool(),
            state.clock(),
            &scope,
            p.participant_group_id.as_deref(),
            &bytes,
        )
        .await?;
        Ok::<_, CorporateError>(CorporateParticipantImportPreviewDto::from_preview(&v))
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Konfirmasi impor peserta (US-1907 AC2, AC5, AC14): kirim berkas yang sama dengan pratinjau. Hanya baris sah yang
/// diimpor; peserta yang sudah terdaftar tidak digandakan dan datanya tidak ditimpa.
#[utoipa::path(
    post,
    path = "/v1/corporate/participant-imports",
    tag = "corporate-participants",
    operation_id = "corporate_participant_import_confirm",
    security(("bearer" = [])),
    params(CorporateParticipantImportConfirmParams),
    request_body(description = "Berkas CSV atau XLSX yang sama persis dengan pratinjau.", content(
        (String = "text/csv"),
        ("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet")
    )),
    responses(
        (status = 201, description = "Impor dikonfirmasi.", body = CorporateParticipantImportCreatedEnvelope, content_type = "application/json"),
        (status = 200, description = "Kiriman ulang: hasil impor yang sudah dikonfirmasi dengan ID ini.", body = CorporateParticipantImportEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Grup tujuan tidak ditemukan, sudah dihapus, atau milik perusahaan lain, atau ID impor milik perusahaan lain; tidak ada yang tersimpan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3132: hasil per baris berubah sejak pratinjau (peserta atau anggota grup berubah, atau berkas berbeda); muat pratinjau baru. 3006: ID impor sudah dipakai dengan grup atau berkas berbeda.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Berkas melebihi 2.097.152 byte (PB-23).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan `text/csv` atau XLSX, atau isi berkas berupa dokumen Office lama (.xls), Excel terkunci password, atau ZIP yang bukan buku kerja XLSX (mis. .xlsb, .ods).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid, seluruh berkas ditolak (isian `file`), atau tidak ada peserta baru maupun anggota grup baru (`nothing_to_import`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "1006: terlalu banyak pratinjau dan konfirmasi impor dari akun ini (30 per menit, dihitung bersama).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn confirm_participant_import(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    headers: HeaderMap,
    params: Result<Query<CorporateParticipantImportConfirmParams>, QueryRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let r = async {
        require_supported_media(&headers)?;
        import_service::check_rate(state.participant_import_limit(), &scope, CONFIRM_ROUTE)?;
        let Query(p) = params.map_err(query_error)?;
        let bytes = match body {
            Ok(b) => b,
            Err(e) => {
                import_service::check_group_only(
                    state.pool(),
                    &scope,
                    CONFIRM_ROUTE,
                    p.participant_group_id.as_deref(),
                )
                .await?;
                return Err(body_error(&e));
            }
        };
        let input = ConfirmInput {
            participant_import_id: &p.participant_import_id,
            preview_version: &p.preview_version,
            participant_group_id: p.participant_group_id.as_deref(),
        };
        let outcome =
            import_service::confirm(state.pool(), state.clock(), &scope, &input, &bytes).await?;
        Ok::<_, CorporateError>(match outcome {
            ConfirmOutcome::New(c) => (true, CorporateParticipantImportDto::from_confirmed(&c)?),
            ConfirmOutcome::Replayed(c) => {
                (false, CorporateParticipantImportDto::from_confirmed(&c)?)
            }
        })
    }
    .await;
    match r {
        Ok((true, d)) => {
            no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response())
        }
        Ok((false, d)) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}
