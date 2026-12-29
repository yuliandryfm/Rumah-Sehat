//! Handler Beranda staf backoffice (CR-055), hanya baca, respons `no-store`:
//!
//! - `GET /backoffice/v1/work-queue-summary`: kebijakan `policy::staff_work_queues` (Verifikator, Layanan Pelanggan,
//!   Keuangan, Super Admin; sub-peran lain `403`, realm lain/tanpa token `401`, oleh middleware).
//! - `GET /backoffice/v1/me/decision-summary`: kebijakan `policy::staff_decisions` (Verifikator, Keuangan, Super
//!   Admin).
//!
//! Tanpa parameter: isi ditentukan sub-peran dan akun sesi (`Principal`); query apa pun diabaikan karena tidak
//! diekstrak. Rincian aturan di `admin_home.rs`.

use super::admin_home::{
    self, DECISION_WINDOW_DAYS, DecisionKind, DecisionsView, HomeError, QueueKind, QueuesView,
};
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::State;
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{ApiError, FieldError, ResponseCode, Success, codes};
use foundation::CorrelationId;
use serde::Serialize;
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;
use time::{Date, OffsetDateTime};
use utoipa::ToSchema;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::staff_work_queues(), routes!(work_queue_summary))
        .routes(policy::staff_decisions(), routes!(decision_summary))
}

impl ApiError for HomeError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::Database => codes::UNAVAILABLE,
            Self::Internal(_) => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        &[]
    }
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: HomeError) -> Response {
    match e {
        HomeError::Database => tracing::error!(error = "database", "staff_home_failed"),
        HomeError::Internal(what) => tracing::error!(error = what, "staff_home_failed"),
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn ts(t: OffsetDateTime) -> Result<String, HomeError> {
    t.format(&Rfc3339)
        .map_err(|_| HomeError::Internal("timestamp"))
}

fn date(d: Date) -> Result<String, HomeError> {
    d.format(format_description!("[year]-[month]-[day]"))
        .map_err(|_| HomeError::Internal("date"))
}

/// Antrean kerja (CR-055). Setiap antrean hanya dikirim ke sub-peran yang lolos kebijakan rute daftar antreannya.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum StaffWorkQueueCode {
    /// Verifikasi identitas pasien "Menunggu verifikasi" (`GET /backoffice/v1/identity-verifications`; Verifikator).
    IdentityVerification,
    /// Verifikasi perusahaan "siap diverifikasi" (dokumen lengkap; isi bawaan `GET /backoffice/v1/corporate-verifications`;
    /// Verifikator).
    CorporateVerification,
    /// Pemulihan akses HR berstatus `new` atau `awaiting_verification`: menunggu Layanan Pelanggan
    /// (`GET /backoffice/v1/corporate-access-recovery-requests`; Layanan Pelanggan dan Verifikator).
    CorporateAccessRecoveryIntake,
    /// Pemulihan akses HR berstatus `new` saja: belum diambil, isi tab "Baru" daftar pemulihan (TD-596; Layanan
    /// Pelanggan dan Verifikator). Bagian dari `corporate_access_recovery_intake`, yang tetap dikirim untuk kompatibilitas.
    CorporateAccessRecoveryNew,
    /// Pemulihan akses HR berstatus `verified`: menunggu keputusan Verifikator (Layanan Pelanggan dan Verifikator).
    CorporateAccessRecoveryApproval,
    /// Persetujuan orang kedua Keuangan: mutasi, alokasi, pembalik (`GET /backoffice/v1/finance-approvals`; Keuangan
    /// dan Super Admin).
    FinanceApproval,
    /// Rekanan berstatus integrasi Terganggu: sinkron gagal terus 30 menit (`GET /backoffice/v1/partner-integrations`;
    /// Super Admin dan Verifikator, US-1405 AC2). "Terlama" = waktu rekanan terlama menjadi Terganggu.
    PartnerIntegrationDisrupted,
}

impl From<QueueKind> for StaffWorkQueueCode {
    fn from(k: QueueKind) -> Self {
        match k {
            QueueKind::IdentityVerification => Self::IdentityVerification,
            QueueKind::CorporateVerification => Self::CorporateVerification,
            QueueKind::AccessRecoveryIntake => Self::CorporateAccessRecoveryIntake,
            QueueKind::AccessRecoveryNew => Self::CorporateAccessRecoveryNew,
            QueueKind::AccessRecoveryApproval => Self::CorporateAccessRecoveryApproval,
            QueueKind::FinanceApproval => Self::FinanceApproval,
            QueueKind::PartnerIntegrationDisrupted => Self::PartnerIntegrationDisrupted,
        }
    }
}

/// Satu antrean kerja.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct StaffWorkQueueDto {
    queue: StaffWorkQueueCode,
    /// Jumlah persis item menunggu (tanpa batas halaman).
    #[schema(minimum = 0, example = 12)]
    waiting_count: i64,
    /// Waktu item terlama mulai menunggu (kunci urutan daftar antreannya: waktu pengajuan untuk verifikasi identitas
    /// dan perusahaan, waktu masuk status sekarang untuk pemulihan akses, waktu permintaan untuk persetujuan Keuangan).
    /// Kosong bila antrean kosong.
    #[schema(format = DateTime, example = "2026-12-07T02:15:00Z")]
    oldest_waiting_since: Option<String>,
}

/// Ringkasan antrean kerja pemanggil (Beranda staf).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct StaffWorkQueueSummaryDto {
    /// Waktu server saat angka dihitung (dasar lama tunggu).
    #[schema(format = DateTime, example = "2026-12-08T03:00:00Z")]
    as_of: String,
    /// Antrean yang boleh dilihat pemanggil, urutan tetap: verifikasi identitas, verifikasi perusahaan, pemulihan akses
    /// (tahap Layanan Pelanggan, bagian `new` saja, tahap Verifikator), persetujuan Keuangan, integrasi rekanan Terganggu.
    queues: Vec<StaffWorkQueueDto>,
}

impl StaffWorkQueueSummaryDto {
    fn from_view(v: QueuesView) -> Result<Self, HomeError> {
        Ok(Self {
            as_of: ts(v.as_of)?,
            queues: v
                .queues
                .into_iter()
                .map(|q| {
                    Ok(StaffWorkQueueDto {
                        queue: q.kind.into(),
                        waiting_count: q.waiting,
                        oldest_waiting_since: q.oldest_since.map(ts).transpose()?,
                    })
                })
                .collect::<Result<Vec<_>, HomeError>>()?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons ringkasan antrean kerja.
    StaffWorkQueueSummaryEnvelope {
        data: StaffWorkQueueSummaryDto
    }
);

/// Jenis keputusan (CR-055). Setiap jenis hanya dikirim ke sub-peran yang lolos kebijakan rute keputusannya.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum StaffDecisionTypeCode {
    /// Setujui/tolak verifikasi identitas pasien (Verifikator).
    IdentityVerification,
    /// Setujui/tolak verifikasi perusahaan (Verifikator).
    CorporateVerification,
    /// Setujui, tolak, atau tutup sebagai penyalahgunaan permintaan pemulihan akses HR (Verifikator).
    CorporateAccessRecovery,
    /// Setujui/tolak mutasi bank, alokasi pembayaran, dan pembaliknya sebagai orang kedua (Keuangan, Super Admin).
    FinanceApproval,
}

impl From<DecisionKind> for StaffDecisionTypeCode {
    fn from(k: DecisionKind) -> Self {
        match k {
            DecisionKind::IdentityVerification => Self::IdentityVerification,
            DecisionKind::CorporateVerification => Self::CorporateVerification,
            DecisionKind::AccessRecovery => Self::CorporateAccessRecovery,
            DecisionKind::FinanceApproval => Self::FinanceApproval,
        }
    }
}

/// Keputusan satu jenis per hari.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct StaffDecisionSeriesDto {
    decision_type: StaffDecisionTypeCode,
    /// Jumlah keputusan per hari, sejajar dengan `dates` (7 angka).
    #[schema(min_items = 7, max_items = 7, example = json!([0, 3, 5, 2, 0, 0, 4]))]
    daily_counts: Vec<i64>,
    /// Jumlah 7 hari.
    #[schema(minimum = 0, example = 14)]
    total: i64,
}

/// Keputusan pemanggil sendiri, 7 hari kalender WIB terakhir termasuk hari ini (Beranda staf).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct StaffDecisionSummaryDto {
    /// Tanggal WIB, terlama dulu; hari terakhir = hari ini.
    #[schema(min_items = 7, max_items = 7, example = json!(["2026-12-02", "2026-12-03", "2026-12-04", "2026-12-05", "2026-12-06", "2026-12-07", "2026-12-08"]))]
    dates: Vec<String>,
    /// Jumlah semua jenis per hari, sejajar dengan `dates`.
    #[schema(min_items = 7, max_items = 7, example = json!([0, 3, 5, 2, 0, 0, 4]))]
    daily_totals: Vec<i64>,
    /// Jumlah semua jenis 7 hari.
    #[schema(minimum = 0, example = 14)]
    total: i64,
    /// Jenis keputusan yang dapat diambil sub-peran pemanggil, urutan tetap: verifikasi identitas, verifikasi
    /// perusahaan, pemulihan akses HR, persetujuan Keuangan.
    series: Vec<StaffDecisionSeriesDto>,
}

fn sum(values: &[i64]) -> Result<i64, HomeError> {
    values.iter().try_fold(0_i64, |acc, n| {
        acc.checked_add(*n)
            .ok_or(HomeError::Internal("decision_total_overflow"))
    })
}

impl StaffDecisionSummaryDto {
    fn from_view(v: DecisionsView) -> Result<Self, HomeError> {
        let mut daily_totals = [0_i64; DECISION_WINDOW_DAYS];
        let mut series = Vec::with_capacity(v.series.len());
        for s in v.series {
            for (t, n) in daily_totals.iter_mut().zip(s.daily.iter()) {
                *t = t
                    .checked_add(*n)
                    .ok_or(HomeError::Internal("decision_total_overflow"))?;
            }
            series.push(StaffDecisionSeriesDto {
                decision_type: s.kind.into(),
                total: sum(&s.daily)?,
                daily_counts: s.daily.to_vec(),
            });
        }
        Ok(Self {
            dates: v
                .window
                .dates
                .iter()
                .map(|d| date(*d))
                .collect::<Result<Vec<_>, _>>()?,
            total: sum(&daily_totals)?,
            daily_totals: daily_totals.to_vec(),
            series,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons keputusan pemanggil 7 hari.
    StaffDecisionSummaryEnvelope {
        data: StaffDecisionSummaryDto
    }
);

/// Jumlah persis item menunggu dan waktu tunggu terlama per antrean kerja yang boleh Anda lihat (Beranda staf,
/// CR-055). Hanya hitungan dan waktu; tanpa data pribadi.
#[utoipa::path(
    get,
    path = "/backoffice/v1/work-queue-summary",
    tag = "staff-home",
    operation_id = "staff_work_queue_summary",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Antrean kerja pemanggil.", body = StaffWorkQueueSummaryEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau dari realm lain, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Verifikator, Layanan Pelanggan, Keuangan, atau Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn work_queue_summary(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = async {
        let v = admin_home::work_queues(state.pool(), state.clock(), &principal).await?;
        StaffWorkQueueSummaryDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Keputusan Anda sendiri per hari kalender WIB, 7 hari terakhir termasuk hari ini (Beranda staf, CR-055): verifikasi
/// identitas, verifikasi perusahaan, dan pemulihan akses HR (Verifikator), serta persetujuan orang kedua Keuangan
/// (Keuangan, Super Admin). Keputusan staf lain tidak pernah dihitung.
#[utoipa::path(
    get,
    path = "/backoffice/v1/me/decision-summary",
    tag = "staff-home",
    operation_id = "staff_decision_summary",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Keputusan pemanggil 7 hari.", body = StaffDecisionSummaryEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah atau dari realm lain, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Verifikator, Keuangan, atau Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn decision_summary(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = async {
        let v = admin_home::decisions(state.pool(), state.clock(), &principal).await?;
        StaffDecisionSummaryDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::identity::admin_home::{DecisionSeries, decision_window};
    use time::macros::datetime;

    #[test]
    fn errors_map_to_registered_codes() {
        assert_eq!(HomeError::Database.response_code().as_str(), "9003");
        assert_eq!(HomeError::Internal("x").response_code().as_str(), "9001");
    }

    // trace: CR-055 (deret sejajar tanggal, total per hari dan per jenis)
    #[test]
    fn decision_summary_totals_add_up_per_day_and_per_type() {
        let v = DecisionsView {
            window: decision_window(datetime!(2026-12-08 03:00 UTC)).unwrap(),
            series: vec![
                DecisionSeries {
                    kind: DecisionKind::IdentityVerification,
                    daily: [1, 0, 0, 0, 0, 0, 2],
                },
                DecisionSeries {
                    kind: DecisionKind::FinanceApproval,
                    daily: [0, 0, 3, 0, 0, 0, 1],
                },
            ],
        };
        let d = serde_json::to_value(StaffDecisionSummaryDto::from_view(v).unwrap()).unwrap();
        assert_eq!(d["dates"][0], "2026-12-02");
        assert_eq!(d["dates"][6], "2026-12-08");
        assert_eq!(d["daily_totals"], serde_json::json!([1, 0, 3, 0, 0, 0, 3]));
        assert_eq!(d["total"], 7);
        assert_eq!(d["series"][0]["decision_type"], "identity_verification");
        assert_eq!(d["series"][0]["total"], 3);
        assert_eq!(d["series"][1]["decision_type"], "finance_approval");
        assert_eq!(
            d["series"][1]["daily_counts"],
            serde_json::json!([0, 0, 3, 0, 0, 0, 1])
        );
    }
}
