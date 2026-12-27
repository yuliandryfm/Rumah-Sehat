//! Handler ringkasan hasil peserta pesanan korporat (US-1914, KEPUTUSAN-1789). Lihat `result_summary.rs`.
//!
//! HR (realm `korporat`, kebijakan `policy::hr_orders`; perusahaan dari keanggotaan sesi; pesanan perusahaan lain dan ID
//! rusak `404` `3001`; terdaftar di harness isolasi `tests/corporate_isolation.rs`):
//! - `GET /v1/corporate/orders/{corporate_order_id}/result-summaries`: daftar peserta berhalaman dengan kesimpulan
//!   hanya bagi peserta yang persetujuannya aktif (E-05);
//! - `GET /v1/corporate/orders/{corporate_order_id}/result-summaries/{corporate_participant_id}`: satu peserta (E-05,
//!   hasil gagal bila tidak dibuka);
//! - `GET /v1/corporate/orders/{corporate_order_id}/result-summary-export`: berkas CSV seluruh peserta (E-12).
//!
//! Back Office (realm `admin`, kebijakan `policy::attendance_recorder`, Layanan Pelanggan), hanya menulis:
//! - `POST /backoffice/v1/corporate-orders/{corporate_order_id}/result-summaries`: catat dari laporan klinik (E-09).
//!
//! Semua respons `no-store` (AC8); berkas ekspor dibangun di memori dan tidak disimpan.

use super::attendance_http::{body_error, fail, no_store, page_params};
use super::dto::CorporateOrderListParams;
use super::result_summary::{
    self as summary, BackofficeRecord, Conclusion, DetailView, ExportFile, ListItem, ListView,
};
use crate::app::AppState;
use crate::http_support::ApiSuccess;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{CorporateScope, PolicyRouter, Principal};
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::routes;

pub(super) fn hr_router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::hr_orders(), routes!(hr_list))
        .routes(policy::hr_orders(), routes!(hr_detail))
        .routes(policy::hr_orders(), routes!(hr_export))
}

pub(super) fn backoffice_router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(policy::attendance_recorder(), routes!(backoffice_record))
}

/// Kesimpulan kelaikan yang dibagikan peserta (KEPUTUSAN-1789). Daftar final menunggu konfirmasi konsultan medis
/// (PT-65).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporateResultConclusionDto {
    /// Fit.
    Fit,
    /// Fit dengan catatan.
    FitWithNotes,
    /// Tidak fit sementara.
    TemporarilyUnfit,
}

impl From<Conclusion> for CorporateResultConclusionDto {
    fn from(c: Conclusion) -> Self {
        match c {
            Conclusion::Fit => Self::Fit,
            Conclusion::FitWithNotes => Self::FitWithNotes,
            Conclusion::TemporarilyUnfit => Self::TemporarilyUnfit,
        }
    }
}

impl From<CorporateResultConclusionDto> for Conclusion {
    fn from(c: CorporateResultConclusionDto) -> Self {
        match c {
            CorporateResultConclusionDto::Fit => Self::Fit,
            CorporateResultConclusionDto::FitWithNotes => Self::FitWithNotes,
            CorporateResultConclusionDto::TemporarilyUnfit => Self::TemporarilyUnfit,
        }
    }
}

/// Satu peserta di daftar ringkasan HR. Tanpa kontak, data akun pasien, status kehadiran, atau data hasil lain.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateResultSummaryItemDto {
    /// ID peserta perusahaan.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    participant_id: String,
    /// Nama peserta di daftar pesanan; `null` bila peserta tidak lagi terdaftar (`registered: false`).
    #[schema(required, example = "Siti Rahma")]
    full_name: Option<String>,
    /// Nomor induk karyawan; `null` bila tidak diisi atau peserta tidak lagi terdaftar.
    #[schema(required, example = "EMP-0012")]
    employee_number: Option<String>,
    /// `false` = data peserta sudah dihapus atau dianonimkan: tampilkan "Peserta tidak lagi terdaftar" tanpa nama, nomor
    /// induk, atau tautan detail (KEPUTUSAN-3106). Kesimpulannya selalu `null`.
    #[schema(example = true)]
    registered: bool,
    /// Kesimpulan kelaikan; `null` = "Ringkasan tidak tersedia". Satu jawaban yang sama untuk peserta yang belum atau
    /// tidak lagi menyetujui berbagi dan untuk ringkasan yang belum ada: HR tidak dapat membedakannya.
    #[schema(required)]
    conclusion: Option<CorporateResultConclusionDto>,
}

impl From<ListItem> for CorporateResultSummaryItemDto {
    fn from(i: ListItem) -> Self {
        Self {
            participant_id: i.participant_id.hyphenated().to_string(),
            registered: i.identity.registered(),
            full_name: i.identity.full_name,
            employee_number: i.identity.employee_number,
            conclusion: i.conclusion.map(Into::into),
        }
    }
}

/// Daftar ringkasan satu halaman, urut nama; peserta yang tidak lagi terdaftar di akhir, urut ID peserta. Tanpa
/// jumlah, persentase, atau statistik (US-1914 AC7).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateResultSummaryListDto {
    items: Vec<CorporateResultSummaryItemDto>,
    /// Cursor halaman berikutnya; `null` bila tidak ada.
    #[schema(required)]
    next_cursor: Option<String>,
    /// Apakah masih ada peserta setelah halaman ini.
    has_more: bool,
}

impl From<ListView> for CorporateResultSummaryListDto {
    fn from(v: ListView) -> Self {
        Self {
            items: v.items.into_iter().map(Into::into).collect(),
            next_cursor: v.meta.next_cursor,
            has_more: v.meta.has_more,
        }
    }
}

envelope_schema!(
    /// Daftar ringkasan hasil peserta.
    CorporateResultSummaryListEnvelope {
        data: CorporateResultSummaryListDto
    }
);

/// Ringkasan hasil peserta perusahaan Anda yang memberi persetujuan berbagi (US-1914 AC1, AC2): satu halaman peserta
/// pesanan Terjadwal atau Selesai, urut nama (peserta yang tidak lagi terdaftar di akhir, urut ID peserta, bukan nama).
/// Kesimpulan hanya untuk peserta yang persetujuannya aktif saat permintaan; lainnya `conclusion` kosong (teks seragam "Ringkasan tidak tersedia"). Tanpa hasil lengkap, jumlah, atau statistik.
/// Pembukaan tercatat di audit. Pesanan perusahaan lain dijawab sama dengan pesanan yang tidak ada (KU-03).
#[utoipa::path(
    get,
    path = "/v1/corporate/orders/{corporate_order_id}/result-summaries",
    tag = "corporate-orders",
    operation_id = "corporate_order_result_summaries",
    security(("bearer" = [])),
    params(
        ("corporate_order_id" = String, Path, description = "ID pesanan (UUID)."),
        CorporateOrderListParams
    ),
    responses(
        (status = 200, description = "Daftar ringkasan (tanpa cache).", body = CorporateResultSummaryListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pesanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3292: pesanan belum Terjadwal atau Selesai.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid: limit, atau cursor yang bukan dari `data.next_cursor` daftar dan pesanan ini (dirusak, dari pesanan atau daftar lain, atau bentuk lama berisi ID peserta saja; TD-2240).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (tanpa data).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn hr_list(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
    params: Result<Query<CorporateOrderListParams>, QueryRejection>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CorporateError::NotFound)?;
        let v = summary::list(
            state.pool(),
            state.clock(),
            state.corporate_result_summary_keyring(),
            &scope,
            id,
            page_params(&params),
        )
        .await?;
        Ok::<_, CorporateError>(CorporateResultSummaryListDto::from(v))
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Ringkasan satu peserta.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateResultSummaryDetailDto {
    /// ID peserta perusahaan.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    participant_id: String,
    /// Nama peserta di daftar pesanan; `null` bila peserta tidak lagi terdaftar (`registered: false`).
    #[schema(required, example = "Siti Rahma")]
    full_name: Option<String>,
    /// Nomor induk karyawan; `null` bila tidak diisi atau peserta tidak lagi terdaftar.
    #[schema(required, example = "EMP-0012")]
    employee_number: Option<String>,
    /// `false` = data peserta sudah dihapus atau dianonimkan: tampilkan "Peserta tidak lagi terdaftar" tanpa nama, nomor
    /// induk, atau tautan detail (KEPUTUSAN-3106). Kesimpulannya selalu `null`.
    #[schema(example = true)]
    registered: bool,
    /// Kesimpulan kelaikan; `null` = "Ringkasan tidak tersedia" (jawaban seragam, lihat daftar).
    #[schema(required)]
    conclusion: Option<CorporateResultConclusionDto>,
}

impl From<DetailView> for CorporateResultSummaryDetailDto {
    fn from(v: DetailView) -> Self {
        Self {
            participant_id: v.participant_id.hyphenated().to_string(),
            registered: v.identity.registered(),
            full_name: v.identity.full_name,
            employee_number: v.identity.employee_number,
            conclusion: v.conclusion.map(Into::into),
        }
    }
}

envelope_schema!(
    /// Ringkasan hasil satu peserta.
    CorporateResultSummaryDetailEnvelope {
        data: CorporateResultSummaryDetailDto
    }
);

/// Ringkasan hasil satu peserta perusahaan Anda (US-1914 AC1, AC2). Jawaban seragam bila peserta belum atau tidak lagi
/// menyetujui berbagi, atau ringkasan belum ada (`conclusion` kosong); percobaan yang tidak membuka ringkasan tercatat
/// di audit sebagai akses gagal. Peserta atau pesanan perusahaan lain dijawab sama dengan yang tidak ada.
#[utoipa::path(
    get,
    path = "/v1/corporate/orders/{corporate_order_id}/result-summaries/{corporate_participant_id}",
    tag = "corporate-orders",
    operation_id = "corporate_order_result_summary_detail",
    security(("bearer" = [])),
    params(
        ("corporate_order_id" = String, Path, description = "ID pesanan (UUID)."),
        ("corporate_participant_id" = String, Path, description = "ID peserta perusahaan (UUID).")
    ),
    responses(
        (status = 200, description = "Ringkasan satu peserta (tanpa cache).", body = CorporateResultSummaryDetailEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pesanan atau peserta tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3292: pesanan belum Terjadwal atau Selesai.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (tanpa data).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn hr_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path((raw_order, raw_participant)): Path<(String, String)>,
) -> Response {
    let r = async {
        let order_id = Uuid::parse_str(&raw_order).map_err(|_| CorporateError::NotFound)?;
        let participant_id =
            Uuid::parse_str(&raw_participant).map_err(|_| CorporateError::NotFound)?;
        let v = summary::detail(
            state.pool(),
            state.clock(),
            state.corporate_result_summary_keyring(),
            &scope,
            order_id,
            participant_id,
        )
        .await?;
        Ok::<_, CorporateError>(CorporateResultSummaryDetailDto::from(v))
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Isi berkas CSV ringkasan di dalam amplop JSON (ADR-034; berkas dikirim sebagai teks dan disimpan browser sebagai
/// `.csv`).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateResultSummaryExportDto {
    /// Nama berkas yang disarankan (huruf, angka, dan tanda hubung).
    #[schema(example = "ringkasan-1a2b3c4d.csv")]
    file_name: String,
    /// Jenis isi berkas.
    #[schema(example = "text/csv; charset=utf-8")]
    content_type: String,
    /// Isi CSV (UTF-8 dengan BOM, baris CRLF, RFC 4180); sel yang dapat dibaca spreadsheet sebagai rumus diberi awalan `'`.
    content: String,
}

envelope_schema!(
    /// Berkas CSV ringkasan hasil peserta.
    CorporateResultSummaryExportEnvelope {
        data: CorporateResultSummaryExportDto
    }
);

/// Unduh ringkasan hasil satu pesanan perusahaan Anda sebagai CSV (US-1914 AC5): nama, nomor induk karyawan, dan
/// ringkasan seluruh peserta pesanan. Kesimpulan hanya untuk peserta yang persetujuannya aktif saat unduhan; lainnya
/// "Ringkasan tidak tersedia". Peserta yang tidak lagi terdaftar ditulis "Peserta tidak lagi terdaftar" tanpa nama dan
/// nomor induk. Sel yang dapat dibaca spreadsheet sebagai rumus diberi awalan `'`. Unduhan tercatat di
/// audit sebelum isi dikirim; berkas tidak disimpan di server. Ringkasan yang sudah diunduh tidak ikut terhapus bila
/// peserta menarik persetujuan kemudian.
#[utoipa::path(
    get,
    path = "/v1/corporate/orders/{corporate_order_id}/result-summary-export",
    tag = "corporate-orders",
    operation_id = "corporate_order_result_summary_export",
    security(("bearer" = [])),
    params(("corporate_order_id" = String, Path, description = "ID pesanan (UUID).")),
    responses(
        (status = 200, description = "Isi berkas CSV ringkasan (tanpa cache).", body = CorporateResultSummaryExportEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pesanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3292: pesanan belum Terjadwal atau Selesai.", body = ErrorEnvelope, content_type = "application/json"),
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
        summary::export(
            state.pool(),
            state.clock(),
            state.corporate_result_summary_keyring(),
            &scope,
            id,
        )
        .await
    }
    .await;
    match r {
        Ok(ExportFile { filename, body }) => {
            let d = CorporateResultSummaryExportDto {
                file_name: filename,
                content_type: "text/csv; charset=utf-8".to_owned(),
                content: body,
            };
            no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response())
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Satu catatan ringkasan.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct BackofficeResultSummaryRecordDto {
    /// `participant_ref` dari daftar kehadiran pesanan ini.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    participant_ref: String,
    conclusion: CorporateResultConclusionDto,
}

/// Catatan ringkasan dari laporan klinik: 1-50 peserta, masing-masing sekali.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct BackofficeResultSummaryRequest {
    #[schema(min_items = 1, max_items = 50)]
    records: Vec<BackofficeResultSummaryRecordDto>,
}

/// Hasil pencatatan. Tanpa nilai kesimpulan: Back Office tidak membaca ringkasan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ResultSummaryRecordedDto {
    /// Ringkasan yang baru dicatat (atau menggantikan yang berlaku).
    #[schema(example = 3)]
    recorded_count: u64,
}

envelope_schema!(
    /// Hasil pencatatan ringkasan hasil.
    ResultSummaryRecordedEnvelope {
        data: ResultSummaryRecordedDto
    }
);

fn parse_records(
    req: BackofficeResultSummaryRequest,
) -> Result<Vec<BackofficeRecord>, CorporateError> {
    let mut errors = Vec::new();
    let mut out = Vec::with_capacity(req.records.len());
    for (i, r) in req.records.into_iter().enumerate() {
        match Uuid::parse_str(&r.participant_ref) {
            Ok(id) => out.push(BackofficeRecord {
                participant_ref: id,
                conclusion: r.conclusion.into(),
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

/// Catat ringkasan hasil peserta dari laporan klinik pelaksana: kesimpulan kelaikan yang ditetapkan dokter pemeriksa
/// (Fit, Fit dengan catatan, Tidak fit sementara), tanpa diagnosis dan tanpa nilai lab (KEPUTUSAN-1789). Mulai hari
/// pelaksanaan; koreksi dicatat sebagai catatan baru yang menggantikan yang berlaku. Endpoint hanya menulis: tidak ada
/// cara membaca ringkasan lewat Back Office, dan respons tidak memuat kesimpulan. Satu catatan salah menolak seluruh
/// permintaan. Hanya peserta yang tercatat Hadir di kehadiran pesanan; peserta Tidak hadir atau yang kehadirannya belum
/// dicatat menolak seluruh permintaan dengan galat per catatan `not_attended`. Tercatat di audit tanpa nilai kesimpulan.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-orders/{corporate_order_id}/result-summaries",
    tag = "corporate-order-schedule",
    operation_id = "corporate_order_result_summary_record",
    security(("bearer" = [])),
    params(("corporate_order_id" = String, Path, description = "ID pesanan korporat (UUID).")),
    request_body(content = BackofficeResultSummaryRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Ringkasan tersimpan.", body = ResultSummaryRecordedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pesanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3292: pesanan belum Terjadwal atau Selesai. 3293: hari pelaksanaan belum tiba. 3005: ringkasan sedang dicatat bersamaan; coba lagi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid: jumlah catatan, rujukan peserta tidak valid, berulang, atau bukan peserta pesanan ini (`unknown_participant`), peserta tidak tercatat Hadir (`not_attended`), kesimpulan tidak dikenal, atau field tidak dikenal. Satu catatan salah menolak seluruh permintaan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn backoffice_record(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<BackofficeResultSummaryRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CorporateError::NotFound)?;
        let Json(req) = body.map_err(|e| body_error(&e))?;
        let records = parse_records(req)?;
        let n = summary::backoffice_record(
            state.pool(),
            state.clock(),
            state.corporate_result_summary_keyring(),
            &principal,
            id,
            records,
        )
        .await?;
        Ok::<_, CorporateError>(ResultSummaryRecordedDto { recorded_count: n })
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}
