//! Handler cari dan pilih tenaga kesehatan untuk aplikasi pasien (`/patient/v1/health-workers`, `openapi/pasien.json`,
//! US-303). Setiap rute berkebijakan `Policy::patient()`: token realm `pasien`, akun pasien aktif, dan sesi yang tidak
//! dicabut ditegakkan middleware `authz` sebelum handler. Handler hanya mengurai query/path, memanggil satu fungsi
//! use case, dan memetakan hasil ke envelope ADR-034. DTO tanpa telepon, nomor STR/SIP, akun, tarif rekanan, dan
//! margin (AB-13).

use super::domain::Profession;
use super::patient_search::{
    self as use_case, ConsultationMode, HealthWorkerCard, ModeOffer, OpenSlot, PatientSearchError,
    SearchInput, SlotInput,
};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{Policy, PolicyRouter};
use axum::Extension;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(Policy::patient(), routes!(search_health_workers))
        .routes(Policy::patient(), routes!(health_worker_detail))
        .routes(Policy::patient(), routes!(health_worker_slots))
}

const READ_401: &str = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.";

fn fail(state: &AppState, cid: CorrelationId, e: PatientSearchError) -> Response {
    if let PatientSearchError::Internal(what) = &e {
        tracing::error!(error = *what, "practitioner_patient_search_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

fn query_error() -> PatientSearchError {
    PatientSearchError::Validation(vec![FieldError::new(
        "$query",
        "invalid_format",
        "Parameter tidak valid",
    )])
}

fn ts(t: OffsetDateTime) -> Result<String, PatientSearchError> {
    t.format(&Rfc3339)
        .map_err(|_| PatientSearchError::Internal("timestamp_format"))
}

/// Jenis tenaga kesehatan (US-202 AC1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ProfessionDto {
    /// Dokter.
    Doctor,
    /// Psikolog.
    Psychologist,
    /// Fisioterapis.
    Physiotherapist,
    /// Tenaga medis.
    MedicalStaff,
}

impl From<Profession> for ProfessionDto {
    fn from(p: Profession) -> Self {
        match p {
            Profession::Doctor => Self::Doctor,
            Profession::Psychologist => Self::Psychologist,
            Profession::Physiotherapist => Self::Physiotherapist,
            Profession::MedicalStaff => Self::MedicalStaff,
        }
    }
}

impl ProfessionDto {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Doctor => "doctor",
            Self::Psychologist => "psychologist",
            Self::Physiotherapist => "physiotherapist",
            Self::MedicalStaff => "medical_staff",
        }
    }
}

/// Jenis konsultasi.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ConsultationModeDto {
    /// Chat teks dan foto.
    Chat,
    /// Panggilan video.
    Video,
}

impl From<ConsultationMode> for ConsultationModeDto {
    fn from(m: ConsultationMode) -> Self {
        match m {
            ConsultationMode::Chat => Self::Chat,
            ConsultationMode::Video => Self::Video,
        }
    }
}

impl ConsultationModeDto {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Video => "video",
        }
    }
}

/// Filter dan halaman pencarian tenaga kesehatan (US-303 AC1). Semua filter opsional; tanpa filter = semua tenaga
/// kesehatan yang siap melayani.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct HealthWorkerSearchParams {
    /// Jenis tenaga kesehatan; kosong = semua jenis.
    profession: Option<ProfessionDto>,
    /// Bagian nama tenaga kesehatan (tanpa membedakan huruf besar/kecil, paling banyak 100 karakter).
    #[param(max_length = 100)]
    q: Option<String>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya, dikirim apa adanya (opaque; berisi posisi kartu terakhir
    /// yang sudah diperiksa).
    // Sama dengan `patient_search::MAX_CURSOR_CHARS`.
    #[param(max_length = 591)]
    cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    limit: Option<i64>,
}

/// Filter dan halaman slot kosong satu tenaga kesehatan.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct HealthWorkerSlotParams {
    /// Jenis konsultasi; kosong = semua jenis yang dapat dipesan.
    mode: Option<ConsultationModeDto>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (UUID slot).
    #[param(
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    limit: Option<i64>,
}

/// Klinik penaung tenaga kesehatan (BR-014).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HealthWorkerClinicDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d")]
    id: String,
    /// Nama tampilan klinik.
    #[schema(example = "Klinik Rekanan Sehat")]
    display_name: String,
    #[schema(example = "Kota Makassar")]
    city_name: String,
}

/// Satu jenis konsultasi yang dapat dipesan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ConsultationModeOfferDto {
    mode: ConsultationModeDto,
    /// Harga bayar sesi dalam Rupiah (tarif tenaga kesehatan + margin, AB-10), tanpa PPN dan biaya transaksi.
    #[schema(example = 82500)]
    price_idr: i64,
    /// Durasi sesi dalam menit.
    #[schema(example = 30)]
    duration_minutes: i32,
    /// Waktu mulai slot kosong terdekat untuk jenis ini (RFC 3339, UTC).
    #[schema(example = "2027-03-01T02:00:00Z")]
    next_slot_start_at: String,
}

/// Kartu tenaga kesehatan (US-303 AC2).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HealthWorkerCardDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    id: String,
    /// Nama tenaga kesehatan.
    #[schema(example = "dr. Contoh Sintetis")]
    full_name: String,
    profession: ProfessionDto,
    clinic: HealthWorkerClinicDto,
    /// Jenis yang dapat dipesan (tarif ada dan slot kosong yang masih dapat dipesan), urut chat lalu video; minimal
    /// satu.
    modes: Vec<ConsultationModeOfferDto>,
    /// Slot kosong terdekat di antara jenis yang dapat dipesan (RFC 3339, UTC).
    #[schema(example = "2027-03-01T02:00:00Z")]
    next_slot_start_at: String,
}

fn mode_dto(m: ModeOffer) -> Result<ConsultationModeOfferDto, PatientSearchError> {
    Ok(ConsultationModeOfferDto {
        mode: m.mode.into(),
        price_idr: m.price_idr,
        duration_minutes: m.duration_minutes,
        next_slot_start_at: ts(m.next_slot_start_at)?,
    })
}

fn card_dto(c: HealthWorkerCard) -> Result<HealthWorkerCardDto, PatientSearchError> {
    Ok(HealthWorkerCardDto {
        id: c.id.hyphenated().to_string(),
        full_name: c.full_name,
        profession: c.profession.into(),
        clinic: HealthWorkerClinicDto {
            id: c.clinic.id.hyphenated().to_string(),
            display_name: c.clinic.display_name,
            city_name: c.clinic.city_name,
        },
        modes: c
            .modes
            .into_iter()
            .map(mode_dto)
            .collect::<Result<_, _>>()?,
        next_slot_start_at: ts(c.next_slot_start_at)?,
    })
}

/// Satu slot kosong yang dapat dipilih.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HealthWorkerSlotDto {
    /// ID slot (dipakai saat memesan, US-304).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2e")]
    id: String,
    mode: ConsultationModeDto,
    /// Waktu mulai (RFC 3339, UTC).
    #[schema(example = "2027-03-01T02:00:00Z")]
    start_at: String,
    /// Waktu selesai (RFC 3339, UTC).
    #[schema(example = "2027-03-01T02:30:00Z")]
    end_at: String,
}

fn slot_dto(s: OpenSlot) -> Result<HealthWorkerSlotDto, PatientSearchError> {
    Ok(HealthWorkerSlotDto {
        id: s.id.hyphenated().to_string(),
        mode: s.mode.into(),
        start_at: ts(s.start_at)?,
        end_at: ts(s.end_at)?,
    })
}

envelope_schema!(
    /// Respons satu halaman hasil pencarian tenaga kesehatan.
    HealthWorkerPageEnvelope {
        page: HealthWorkerCardDto,
        HealthWorkerPageData
    }
);
envelope_schema!(
    /// Respons kartu satu tenaga kesehatan.
    HealthWorkerEnvelope {
        data: HealthWorkerCardDto
    }
);
envelope_schema!(
    /// Respons satu halaman slot kosong.
    HealthWorkerSlotPageEnvelope {
        page: HealthWorkerSlotDto,
        HealthWorkerSlotPageData
    }
);

/// Cari tenaga kesehatan yang siap melayani (AB-54) dan punya minimal satu slot yang masih dapat dipesan, berdasarkan
/// jenis dan/atau bagian nama (US-303 AC1). Slot tampil hanya bila pemesanan US-304 akan menerimanya: tidak sedang
/// ditahan pesanan lain yang menunggu pembayaran, dan sisa waktu bayarnya sebelum batas konfirmasi sesi masih cukup
/// (slot yang baru saja mulai dapat masih tampil, slot yang hampir habis tidak). Profesi yang tarifnya belum dapat
/// dipesan karena tanda PPN tidak tampil. Kartu memuat nama, jenis, klinik penaung, harga dan durasi per jenis konsultasi,
/// serta slot terdekat (AC2). Urut slot kosong terdekat kartu (di antara jenis yang dapat dipesan) lebih dahulu; slot
/// sama cepat diurut nama, lalu ID. Slot terdekat yang terpesan, lewat, atau ditambah di antara dua halaman dapat
/// menggeser kartu, sehingga kartu yang sama dapat muncul lagi di halaman berikutnya (saring dengan `id`). Halaman
/// kosong bukan galat (AC3).
#[utoipa::path(
    get,
    path = "/patient/v1/health-workers",
    tag = "consultation",
    operation_id = "patient_health_worker_search",
    security(("bearer" = [])),
    params(HealthWorkerSearchParams),
    responses(
        (status = 200, description = "Satu halaman tenaga kesehatan, urut slot kosong terdekat lalu nama.", body = HealthWorkerPageEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (jenis, teks pencarian, cursor, atau jumlah item).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn search_health_workers(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    params: Result<Query<HealthWorkerSearchParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(p) = params.map_err(|_| query_error())?;
        let (items, meta) = use_case::search(
            state.pool(),
            state.clock().now(),
            &SearchInput {
                profession: p.profession.map(ProfessionDto::as_str),
                q: p.q.as_deref(),
                cursor: p.cursor.as_deref(),
                limit: p.limit,
            },
        )
        .await?;
        let items = items
            .into_iter()
            .map(card_dto)
            .collect::<Result<Vec<_>, _>>()?;
        Ok::<_, PatientSearchError>((items, meta))
    }
    .await;
    match r {
        Ok((items, meta)) => {
            ApiSuccess(Success::page(items, meta).with_correlation_id(cid)).into_response()
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Kartu satu tenaga kesehatan (US-303 AC2), dibuka ulang aplikasi sebelum memilih slot. Tenaga kesehatan yang tidak
/// ada atau tidak siap melayani dijawab 404 yang sama.
#[utoipa::path(
    get,
    path = "/patient/v1/health-workers/{health_worker_id}",
    tag = "consultation",
    operation_id = "patient_health_worker_get",
    security(("bearer" = [])),
    params(("health_worker_id" = String, Path, description = "ID tenaga kesehatan (UUID).")),
    responses(
        (status = 200, description = "Kartu tenaga kesehatan.", body = HealthWorkerEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Tenaga kesehatan tidak ada atau tidak siap melayani.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn health_worker_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| PatientSearchError::NotFound)?;
        card_dto(use_case::detail(state.pool(), state.clock().now(), id).await?)
    }
    .await;
    match r {
        Ok(c) => ApiSuccess(Success::ok(c).with_correlation_id(cid)).into_response(),
        Err(e) => fail(&state, cid, e),
    }
}

/// Slot kosong yang masih dapat dipesan satu tenaga kesehatan untuk jenis yang dapat dipesan (US-303 "melihat
/// jadwalnya"; dipilih saat memesan US-304 AC1), urut waktu mulai. Syarat slot sama dengan pencarian (tidak sedang
/// ditahan, sisa waktu bayar cukup). Tenaga kesehatan yang tidak ada atau tidak siap melayani
/// dijawab 404 yang sama.
#[utoipa::path(
    get,
    path = "/patient/v1/health-workers/{health_worker_id}/slots",
    tag = "consultation",
    operation_id = "patient_health_worker_slot_list",
    security(("bearer" = [])),
    params(
        ("health_worker_id" = String, Path, description = "ID tenaga kesehatan (UUID)."),
        HealthWorkerSlotParams
    ),
    responses(
        (status = 200, description = "Satu halaman slot kosong, urut waktu mulai.", body = HealthWorkerSlotPageEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Tenaga kesehatan tidak ada atau tidak siap melayani.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (jenis konsultasi, cursor, atau jumlah item).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn health_worker_slots(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    Path(raw): Path<String>,
    params: Result<Query<HealthWorkerSlotParams>, QueryRejection>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| PatientSearchError::NotFound)?;
        let Query(p) = params.map_err(|_| query_error())?;
        let (items, meta) = use_case::slots(
            state.pool(),
            state.clock().now(),
            id,
            &SlotInput {
                mode: p.mode.map(ConsultationModeDto::as_str),
                cursor: p.cursor.as_deref(),
                limit: p.limit,
            },
        )
        .await?;
        let items = items
            .into_iter()
            .map(slot_dto)
            .collect::<Result<Vec<_>, _>>()?;
        Ok::<_, PatientSearchError>((items, meta))
    }
    .await;
    match r {
        Ok((items, meta)) => {
            ApiSuccess(Success::page(items, meta).with_correlation_id(cid)).into_response()
        }
        Err(e) => fail(&state, cid, e),
    }
}
