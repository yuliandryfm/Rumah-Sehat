//! Handler kehadiran peserta pesanan korporat (US-1912, KEPUTUSAN-1788). Lihat `attendance.rs`.
//!
//! HR (realm `korporat`, kebijakan `policy::hr_orders`; perusahaan dari keanggotaan sesi; pesanan perusahaan lain dan ID
//! rusak `404` `3001`; terdaftar di harness isolasi `tests/corporate_isolation.rs`):
//! - `GET /v1/corporate/orders/{corporate_order_id}/attendance`: rekap jumlah dan daftar peserta berhalaman (E-05);
//! - `GET /v1/corporate/orders/{corporate_order_id}/attendance-export`: berkas CSV seluruh peserta (E-12).
//!
//! Back Office (realm `admin`, kebijakan `policy::attendance_recorder`, Layanan Pelanggan):
//! - `GET /backoffice/v1/corporate-orders/{corporate_order_id}/attendance`: daftar peserta dengan kehadiran berlaku (E-05);
//! - `POST /backoffice/v1/corporate-orders/{corporate_order_id}/attendance`: catat dari laporan klinik (E-09).
//!
//! Semua respons `no-store`; berkas ekspor dibangun di memori, dikirim sebagai teks CSV di amplop JSON, dan tidak
//! disimpan (US-1912 AC6).

use super::attendance::{
    self, AttendanceCounts, AttendanceSource, AttendanceState, AttendanceStatus, BackofficeItem,
    BackofficeRecord, BackofficeView, PageParams, RecapCounts, RecapItem, RecapView,
};
use super::dto::CorporateOrderListParams;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::invitation::dto::CorporateInvitationDto;
use crate::modules::corporate::policy;
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{CorporateScope, PolicyRouter, Principal};
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use utoipa_axum::routes;

pub(super) fn hr_router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::hr_orders(), routes!(hr_recap))
        .routes(policy::hr_orders(), routes!(hr_export))
}

pub(super) fn backoffice_router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(
        policy::attendance_recorder(),
        routes!(backoffice_list, backoffice_record),
    )
}

pub(super) fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

pub(super) fn fail(state: &AppState, cid: CorrelationId, e: CorporateError) -> Response {
    if let CorporateError::Internal(what) = &e {
        tracing::error!(error = *what, "corporate_attendance_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn ts(t: OffsetDateTime) -> Result<String, CorporateError> {
    t.format(&Rfc3339)
        .map_err(|_| CorporateError::Internal("timestamp"))
}

pub(super) fn page_params(
    params: &Result<Query<CorporateOrderListParams>, QueryRejection>,
) -> PageParams<'_> {
    params
        .as_ref()
        .map(|Query(p)| (p.cursor.as_deref(), p.limit))
        .map_err(|_| {
            CorporateError::Validation(vec![FieldError::new(
                "$query",
                "invalid_format",
                "Parameter tidak valid",
            )])
        })
}

/// Status kehadiran peserta (US-1912 AC1).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporateAttendanceStatusDto {
    /// Hadir: peserta datang dan pemeriksaan dimulai pada hari layanan (KEPUTUSAN-1788).
    Attended,
    /// Tidak hadir.
    Absent,
    /// Belum dicatat klinik atau Layanan Pelanggan.
    NotRecorded,
}

impl From<AttendanceState> for CorporateAttendanceStatusDto {
    fn from(s: AttendanceState) -> Self {
        match s {
            AttendanceState::Attended => Self::Attended,
            AttendanceState::Absent => Self::Absent,
            AttendanceState::NotRecorded => Self::NotRecorded,
        }
    }
}

/// Jumlah peserta per status kehadiran untuk seluruh pesanan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateAttendanceCountsDto {
    /// Semua peserta pesanan.
    #[schema(example = 25)]
    total: i64,
    #[schema(example = 18)]
    attended: i64,
    #[schema(example = 2)]
    absent: i64,
    #[schema(example = 5)]
    not_recorded: i64,
}

impl From<RecapCounts> for CorporateAttendanceCountsDto {
    fn from(c: RecapCounts) -> Self {
        Self {
            total: c.total,
            attended: c.attended,
            absent: c.absent,
            not_recorded: c.not_recorded,
        }
    }
}

/// Satu peserta di rekap kehadiran HR. Tanpa kontak, data akun pasien, maupun data hasil pemeriksaan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateAttendanceItemDto {
    /// ID peserta perusahaan.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    participant_id: String,
    /// Nama peserta di daftar pesanan; `null` bila peserta tidak lagi terdaftar (`registered: false`).
    #[schema(required, example = "Siti Rahma")]
    full_name: Option<String>,
    /// Nomor induk karyawan; `null` bila tidak diisi atau peserta tidak lagi terdaftar.
    #[schema(required, example = "EMP-0012")]
    employee_number: Option<String>,
    /// `false` = data peserta sudah dihapus atau dianonimkan: tampilkan "Peserta tidak lagi terdaftar" tanpa nama dan
    /// nomor induk (KEPUTUSAN-3106). Status undangan dan kehadiran tetap dikirim.
    #[schema(example = true)]
    registered: bool,
    invitation: CorporateInvitationDto,
    attendance_status: CorporateAttendanceStatusDto,
    /// Waktu kehadiran terakhir dicatat (RFC 3339); `null` bila belum dicatat.
    #[schema(required, format = DateTime, example = "2027-03-01T02:15:00Z")]
    attendance_recorded_at: Option<String>,
}

impl CorporateAttendanceItemDto {
    fn from_item(i: RecapItem) -> Result<Self, CorporateError> {
        Ok(Self {
            participant_id: i.participant_id.hyphenated().to_string(),
            registered: i.identity.registered(),
            full_name: i.identity.full_name,
            employee_number: i.identity.employee_number,
            invitation: CorporateInvitationDto::from_view(i.invitation)?,
            attendance_status: i.attendance.into(),
            attendance_recorded_at: i.recorded_at.map(ts).transpose()?,
        })
    }
}

/// Rekap kehadiran satu pesanan: jumlah seluruh pesanan dan satu halaman peserta urut nama (peserta yang tidak lagi
/// terdaftar di akhir, urut ID peserta).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateAttendanceRecapDto {
    counts: CorporateAttendanceCountsDto,
    items: Vec<CorporateAttendanceItemDto>,
    /// Cursor halaman berikutnya; `null` bila tidak ada.
    #[schema(required)]
    next_cursor: Option<String>,
    /// Apakah masih ada peserta setelah halaman ini.
    has_more: bool,
}

impl CorporateAttendanceRecapDto {
    fn from_view(v: RecapView) -> Result<Self, CorporateError> {
        Ok(Self {
            counts: v.counts.into(),
            items: v
                .items
                .into_iter()
                .map(CorporateAttendanceItemDto::from_item)
                .collect::<Result<_, _>>()?,
            next_cursor: v.meta.next_cursor,
            has_more: v.meta.has_more,
        })
    }
}

envelope_schema!(
    /// Rekap kehadiran pesanan.
    CorporateAttendanceRecapEnvelope {
        data: CorporateAttendanceRecapDto
    }
);

/// Rekap kehadiran peserta satu pesanan perusahaan Anda yang Terjadwal atau Selesai (US-1912 AC1, AC2): jumlah hadir,
/// tidak hadir, dan belum dicatat untuk seluruh pesanan, lalu peserta urut nama (yang tidak lagi terdaftar di akhir,
/// urut ID peserta) dengan status undangan dan status kehadiran. Kehadiran dicatat klinik pelaksana (lewat integrasi) atau Layanan Pelanggan dari laporan klinik. Tanpa
/// nilai hasil, berkas hasil, catatan pemeriksa, atau penanda turunan hasil. Peserta yang datanya sudah dihapus atau
/// dianonimkan dikirim tanpa nama dan nomor induk (`registered: false`). Pembukaan tercatat di audit. Pesanan
/// perusahaan lain dijawab sama dengan pesanan yang tidak ada (KU-03).
#[utoipa::path(
    get,
    path = "/v1/corporate/orders/{corporate_order_id}/attendance",
    tag = "corporate-orders",
    operation_id = "corporate_order_attendance_recap",
    security(("bearer" = [])),
    params(
        ("corporate_order_id" = String, Path, description = "ID pesanan (UUID)."),
        CorporateOrderListParams
    ),
    responses(
        (status = 200, description = "Rekap kehadiran.", body = CorporateAttendanceRecapEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pesanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3290: pesanan belum Terjadwal atau Selesai.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid: limit, atau cursor yang bukan dari `data.next_cursor` daftar dan pesanan ini (dirusak, dari pesanan atau daftar lain, atau bentuk lama berisi ID peserta saja; TD-2240).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (tanpa data).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn hr_recap(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
    params: Result<Query<CorporateOrderListParams>, QueryRejection>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CorporateError::NotFound)?;
        let v = attendance::recap(
            state.pool(),
            state.clock(),
            state.corporate_invitations().settings(),
            &scope,
            id,
            page_params(&params),
        )
        .await?;
        CorporateAttendanceRecapDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Isi berkas CSV rekap kehadiran di dalam amplop JSON (ADR-034; daftar endpoint berkas non-JSON hanya berubah dengan
/// persetujuan user, jadi berkas dikirim sebagai teks dan disimpan browser sebagai `.csv`).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateAttendanceExportDto {
    /// Nama berkas yang disarankan (huruf, angka, dan tanda hubung).
    #[schema(example = "kehadiran-1a2b3c4d.csv")]
    file_name: String,
    /// Jenis isi berkas.
    #[schema(example = "text/csv; charset=utf-8")]
    content_type: String,
    /// Isi CSV (UTF-8 dengan BOM, baris CRLF, RFC 4180); sel yang dapat dibaca spreadsheet sebagai rumus diberi awalan `'`.
    content: String,
}

envelope_schema!(
    /// Berkas CSV rekap kehadiran.
    CorporateAttendanceExportEnvelope {
        data: CorporateAttendanceExportDto
    }
);

/// Unduh rekap kehadiran satu pesanan perusahaan Anda sebagai CSV (US-1912 AC3): nama, nomor induk karyawan, status
/// undangan, dan status kehadiran seluruh peserta pesanan, hanya peserta perusahaan Anda. Peserta yang tidak lagi
/// terdaftar ditulis "Peserta tidak lagi terdaftar" tanpa nama dan nomor induk. Sel yang dapat dibaca spreadsheet
/// sebagai rumus diberi awalan `'`. Unduhan tercatat di audit sebelum isi dikirim; berkas tidak disimpan
/// di server.
#[utoipa::path(
    get,
    path = "/v1/corporate/orders/{corporate_order_id}/attendance-export",
    tag = "corporate-orders",
    operation_id = "corporate_order_attendance_export",
    security(("bearer" = [])),
    params(("corporate_order_id" = String, Path, description = "ID pesanan (UUID).")),
    responses(
        (status = 200, description = "Isi berkas CSV rekap kehadiran (tanpa cache).", body = CorporateAttendanceExportEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pesanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3290: pesanan belum Terjadwal atau Selesai.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (tidak ada berkas).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn hr_export(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CorporateError::NotFound)?;
        attendance::export(
            state.pool(),
            state.clock(),
            state.corporate_invitations().settings(),
            &scope,
            id,
        )
        .await
    }
    .await;
    match r {
        Ok(file) => {
            let d = CorporateAttendanceExportDto {
                file_name: file.filename,
                content_type: "text/csv; charset=utf-8".to_owned(),
                content: file.body,
            };
            no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response())
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Pencatat kehadiran berlaku.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum BackofficeAttendanceSourceDto {
    /// Dikirim sistem klinik pelaksana lewat integrasi.
    Partner,
    /// Dicatat Layanan Pelanggan dari laporan klinik.
    Backoffice,
}

impl From<AttendanceSource> for BackofficeAttendanceSourceDto {
    fn from(s: AttendanceSource) -> Self {
        match s {
            AttendanceSource::Partner => Self::Partner,
            AttendanceSource::Backoffice => Self::Backoffice,
        }
    }
}

/// Satu peserta di daftar kehadiran Back Office: data minimal untuk mencocokkan laporan klinik.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct BackofficeAttendanceItemDto {
    /// ID peserta dalam pesanan ini (sama dengan `participant_ref` yang diteruskan ke klinik).
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    participant_ref: String,
    #[schema(example = "Siti Rahma")]
    full_name: String,
    #[schema(format = Date, example = "1990-04-12")]
    birth_date: String,
    /// Nomor induk karyawan; `null` bila tidak diisi.
    #[schema(required, example = "EMP-0012")]
    employee_number: Option<String>,
    attendance_status: CorporateAttendanceStatusDto,
    /// Pencatat kehadiran berlaku; `null` bila belum dicatat.
    #[schema(required)]
    recorded_by: Option<BackofficeAttendanceSourceDto>,
    /// Identitas peserta sudah dicocokkan di lokasi layanan menurut catatan berlaku (US-1915 AC4). Hasil lab lengkap
    /// baru dirilis ke akun peserta bila Hadir dan `true`; `false` bila belum dicatat.
    identity_confirmed: bool,
    /// Waktu kehadiran berlaku dicatat (RFC 3339); `null` bila belum dicatat.
    #[schema(required, format = DateTime, example = "2027-03-01T02:15:00Z")]
    recorded_at: Option<String>,
}

impl BackofficeAttendanceItemDto {
    fn from_item(i: BackofficeItem) -> Result<Self, CorporateError> {
        let d = i.birth_date;
        Ok(Self {
            participant_ref: i.participant_ref.hyphenated().to_string(),
            full_name: i.full_name,
            birth_date: format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day()),
            employee_number: i.employee_number,
            attendance_status: i.attendance.into(),
            recorded_by: i.source.map(Into::into),
            identity_confirmed: i.identity_confirmed,
            recorded_at: i.recorded_at.map(ts).transpose()?,
        })
    }
}

/// Daftar kehadiran pesanan untuk Layanan Pelanggan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct BackofficeAttendanceListDto {
    counts: CorporateAttendanceCountsDto,
    /// Hari pelaksanaan sudah tiba sehingga kehadiran dapat dicatat.
    recordable: bool,
    items: Vec<BackofficeAttendanceItemDto>,
    /// Cursor halaman berikutnya; `null` bila tidak ada.
    #[schema(required)]
    next_cursor: Option<String>,
    has_more: bool,
}

impl BackofficeAttendanceListDto {
    fn from_view(v: BackofficeView) -> Result<Self, CorporateError> {
        Ok(Self {
            counts: v.counts.into(),
            recordable: v.recordable,
            items: v
                .items
                .into_iter()
                .map(BackofficeAttendanceItemDto::from_item)
                .collect::<Result<_, _>>()?,
            next_cursor: v.meta.next_cursor,
            has_more: v.meta.has_more,
        })
    }
}

envelope_schema!(
    /// Daftar kehadiran pesanan (Back Office).
    BackofficeAttendanceListEnvelope {
        data: BackofficeAttendanceListDto
    }
);

/// Status yang dicatat dari laporan klinik.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum BackofficeAttendanceRecordStatusDto {
    /// Hadir: peserta datang dan pemeriksaan dimulai pada hari layanan.
    Attended,
    /// Tidak hadir.
    Absent,
}

impl From<BackofficeAttendanceRecordStatusDto> for AttendanceStatus {
    fn from(s: BackofficeAttendanceRecordStatusDto) -> Self {
        match s {
            BackofficeAttendanceRecordStatusDto::Attended => Self::Attended,
            BackofficeAttendanceRecordStatusDto::Absent => Self::Absent,
        }
    }
}

/// Satu catatan kehadiran.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct BackofficeAttendanceRecordDto {
    /// `participant_ref` dari daftar kehadiran pesanan ini.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    participant_ref: String,
    status: BackofficeAttendanceRecordStatusDto,
    /// Laporan klinik menyatakan identitas peserta sudah dicocokkan di lokasi layanan (US-1915 AC4). Hanya untuk
    /// `attended`; bawaan `false`. Hasil lab lengkap baru dirilis ke akun peserta bila Hadir dan `true`.
    #[serde(default)]
    identity_confirmed: bool,
}

/// Catatan kehadiran dari laporan klinik: 1-100 peserta, masing-masing sekali.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct BackofficeAttendanceRequest {
    #[schema(min_items = 1, max_items = 100)]
    records: Vec<BackofficeAttendanceRecordDto>,
}

/// Hasil pencatatan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AttendanceRecordedDto {
    /// Peserta yang status kehadirannya baru dicatat atau berubah.
    #[schema(example = 3)]
    recorded_count: u64,
    /// Peserta yang statusnya sama dengan yang sudah tercatat (tidak ditulis ulang).
    #[schema(example = 0)]
    unchanged_count: u64,
}

impl From<AttendanceCounts> for AttendanceRecordedDto {
    fn from(c: AttendanceCounts) -> Self {
        Self {
            recorded_count: c.recorded,
            unchanged_count: c.unchanged,
        }
    }
}

envelope_schema!(
    /// Hasil pencatatan kehadiran.
    AttendanceRecordedEnvelope {
        data: AttendanceRecordedDto
    }
);

/// Peserta satu pesanan korporat dengan kehadiran berlaku, untuk Layanan Pelanggan yang mencatat kehadiran dari laporan
/// klinik tanpa integrasi (KEPUTUSAN-1788). Nama, tanggal lahir, dan nomor induk karyawan untuk mencocokkan laporan;
/// tanpa kontak. Pembukaan tercatat di audit. Hanya pesanan Terjadwal atau Selesai.
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-orders/{corporate_order_id}/attendance",
    tag = "corporate-order-schedule",
    operation_id = "corporate_order_attendance_backoffice",
    security(("bearer" = [])),
    params(
        ("corporate_order_id" = String, Path, description = "ID pesanan korporat (UUID)."),
        CorporateOrderListParams
    ),
    responses(
        (status = 200, description = "Daftar kehadiran.", body = BackofficeAttendanceListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pesanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3290: pesanan belum Terjadwal atau Selesai.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid: limit, atau cursor yang bukan dari `data.next_cursor` daftar dan pesanan ini (dirusak, dari pesanan atau daftar lain, atau bentuk lama berisi ID peserta saja; TD-2240).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (tanpa data).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn backoffice_list(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    params: Result<Query<CorporateOrderListParams>, QueryRejection>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CorporateError::NotFound)?;
        let v = attendance::backoffice_list(
            state.pool(),
            state.clock(),
            &principal,
            id,
            page_params(&params),
        )
        .await?;
        BackofficeAttendanceListDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

pub(super) fn body_error(e: &JsonRejection) -> CorporateError {
    match e {
        e if crate::http_support::json_body_too_large(e) => CorporateError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => CorporateError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => CorporateError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => CorporateError::BadRequest,
    }
}

fn parse_records(
    req: BackofficeAttendanceRequest,
) -> Result<Vec<BackofficeRecord>, CorporateError> {
    let mut errors = Vec::new();
    let mut out = Vec::with_capacity(req.records.len());
    for (i, r) in req.records.into_iter().enumerate() {
        match Uuid::parse_str(&r.participant_ref) {
            Ok(id) => out.push(BackofficeRecord {
                participant_ref: id,
                status: r.status.into(),
                identity_confirmed: r.identity_confirmed,
            }),
            Err(_) => errors.push(FieldError::new(
                format!("records[{i}].participant_ref"),
                "invalid_format",
                "Rujukan peserta tidak valid",
            )),
        }
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(CorporateError::Validation(errors))
    }
}

/// Catat kehadiran peserta dari laporan klinik pelaksana yang belum terintegrasi (KEPUTUSAN-1788): hadir (peserta datang
/// dan pemeriksaan dimulai pada hari layanan) atau tidak hadir. Mulai hari pelaksanaan; koreksi dicatat sebagai catatan
/// baru yang menggantikan catatan sebelumnya. Satu catatan salah menolak seluruh permintaan. Tercatat di audit.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-orders/{corporate_order_id}/attendance",
    tag = "corporate-order-schedule",
    operation_id = "corporate_order_attendance_record",
    security(("bearer" = [])),
    params(("corporate_order_id" = String, Path, description = "ID pesanan korporat (UUID).")),
    request_body(content = BackofficeAttendanceRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Kehadiran tersimpan (atau tidak ada perubahan).", body = AttendanceRecordedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pesanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3290: pesanan belum Terjadwal atau Selesai. 3291: hari pelaksanaan belum tiba. 3005: kehadiran sedang dicatat bersamaan; coba lagi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid: jumlah catatan, rujukan peserta tidak valid, berulang, atau bukan peserta pesanan ini, status tidak dikenal, konfirmasi identitas untuk peserta yang tidak hadir (`records[i].identity_confirmed`), atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn backoffice_record(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<BackofficeAttendanceRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CorporateError::NotFound)?;
        let Json(req) = body.map_err(|e| body_error(&e))?;
        let records = parse_records(req)?;
        let counts =
            attendance::backoffice_record(state.pool(), state.clock(), &principal, id, records)
                .await?;
        Ok::<_, CorporateError>(AttendanceRecordedDto::from(counts))
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}
