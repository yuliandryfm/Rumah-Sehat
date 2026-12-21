//! Pemantauan dan status integrasi per rekanan (US-1405; ADR-014 butir 7, NFR-INT-03; D-C09).
//!
//! - Kesehatan (DD A18.6, [`super::health_repo`]): gateway mencatat setiap pesan rekanan yang berhasil (pesan masuk
//!   diterima `2xx`, webhook diterima rekanan, pemeriksaan sinkron dijawab sah) dan setiap pesan yang gagal (baris log
//!   galat A18.4 masuk atau keluar). Pencatatan dilakukan di luar jalur bisnis: gagal mencatat tidak mengubah jawaban
//!   (sama dengan log galat), kecuali percobaan webhook yang sudah satu transaksi dengan log percobaannya.
//! - Terganggu (AC2, KEPUTUSAN-2040): rekanan berstatus Aktif yang tidak punya satu pun pesan berhasil selama
//!   [`DISRUPTED_AFTER`] sejak gagal pertama (T-32, ADR-014 butir 7) diubah pekerja menjadi Terganggu dengan pelaku
//!   sistem (E-10) dan dicatat `partner_integration_disrupted` di application log (peringatan tim teknis lewat
//!   Alertmanager); admin melihatnya di Beranda Portal Rekanan dan di atas tabel pemantauan. Jendela 30 menit dihitung
//!   dari yang lebih akhir antara awal rentetan gagal dan waktu status menjadi Aktif, sehingga admin yang mengaktifkan
//!   ulang rekanan mendapat 30 menit penuh.
//! - Pulih (KEPUTUSAN-2041): rekanan Terganggu yang kembali punya pesan berhasil setelah menjadi Terganggu dan tidak lagi
//!   dalam rentetan gagal dikembalikan pekerja ke Aktif (pelaku sistem, E-10).
//! - Ubah status oleh admin (AC1 "ubah status dengan alasan", US-1402 AC2): Super Admin atau Verifikator
//!   (KEPUTUSAN-2042) memilih Uji, Aktif, atau Nonaktif dengan alasan 1-500 karakter; Belum dan Terganggu tidak dapat
//!   dipilih (Terganggu hanya oleh sistem). Status yang berubah sejak layar dibuka = `409 3005` tanpa efek. E-10 tanpa
//!   teks alasan.
//! - KPI-03/KPI-04 (AC3, AB-64): klinik dan lab Aktif dan berintegrasi Aktif, termasuk pengguna RME minimalis.

use super::health_repo::{self, ErrorRow, HealthRow};
use super::repo::RepoError;
use crate::modules::catalog::api::{
    self as catalog, CatalogError, IntegratedPartnerCounts, IntegrationStatusChange,
    PartnerIntegrationRow,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::{AdminSubRole, Principal};
use envelope::{ApiError, FieldError, ResponseCode, codes};
use foundation::{Clock, CorrelationId, Uuid};
use observability::security::{self, AccessDenial};
use sqlx::PgPool;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use time::{Duration, OffsetDateTime};

/// Lama tanpa sinkron berhasil sejak gagal pertama sebelum rekanan Aktif menjadi Terganggu (US-1405 AC2, NFR-INT-03).
pub const DISRUPTED_AFTER: Duration = Duration::minutes(30);

/// Jendela "jumlah galat 24 jam terakhir" (US-1405 AC1).
pub(super) const ERROR_WINDOW: Duration = Duration::hours(24);

/// Galat terbaru di detail pemantauan.
pub(super) const RECENT_ERRORS: i64 = 20;

/// Panjang alasan admin (karakter, setelah dipangkas), sama dengan alasan status rekanan lainnya.
pub(super) const REASON_MAX_CHARS: usize = 500;

/// Pola path rute pemantauan (untuk security log penegakan berlapis).
pub(super) const LIST_ROUTE: &str = "/backoffice/v1/partner-integrations";
pub(super) const DETAIL_ROUTE: &str = "/backoffice/v1/partner-integrations/{partner_id}";
pub(super) const STATUS_ROUTE: &str = "/backoffice/v1/partner-integrations/{partner_id}/status";

/// Sub-peran yang memantau dan mengubah status integrasi (KEPUTUSAN-2042).
pub(super) const ROLES: &[AdminSubRole] = &[AdminSubRole::SuperAdmin, AdminSubRole::Verifier];

/// Objek audit status integrasi rekanan (E-10). Alasan admin tidak pernah disalin ke audit (teks bebas).
static PARTNER_INTEGRATION_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "partner",
    &[
        FieldRule::value("integration_status"),
        FieldRule::name_only("integration_status_reason"),
    ],
);

/// Status integrasi rekanan (DD A5.1, US-1405 AC1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum IntegrationStatus {
    /// Belum.
    NotStarted,
    /// Uji.
    Testing,
    /// Aktif.
    Active,
    /// Terganggu (hanya oleh sistem).
    Disrupted,
    /// Nonaktif.
    Inactive,
}

impl IntegrationStatus {
    pub(super) const ALL: [Self; 5] = [
        Self::NotStarted,
        Self::Testing,
        Self::Active,
        Self::Disrupted,
        Self::Inactive,
    ];

    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::NotStarted => "not_started",
            Self::Testing => "testing",
            Self::Active => "active",
            Self::Disrupted => "disrupted",
            Self::Inactive => "inactive",
        }
    }

    pub(super) fn parse(v: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == v)
    }

    /// Status yang dapat dipilih admin dari status ini: Uji, Aktif, Nonaktif, selain status sekarang.
    pub(super) fn admin_targets(self) -> Vec<Self> {
        [Self::Testing, Self::Active, Self::Inactive]
            .into_iter()
            .filter(|t| *t != self)
            .collect()
    }

    /// Aturan transisi oleh admin.
    pub(super) fn admin_may_set(self, to: Self) -> bool {
        self.admin_targets().contains(&to)
    }
}

/// Galat pemantauan integrasi (kode umum terdaftar, tanpa kode baru).
#[derive(Debug)]
pub enum MonitoringError {
    /// Badan permintaan bukan JSON yang dapat dibaca (400 `1003`).
    BadRequest,
    /// Badan tanpa `Content-Type: application/json` (415 `1004`).
    UnsupportedMediaType,
    /// Badan melewati batas ukuran (413 `1005`).
    PayloadTooLarge,
    /// Bukan Super Admin atau Verifikator walau lolos middleware (403 `2003`; pertahanan berlapis).
    Forbidden,
    /// Rekanan tidak ada atau terhapus (404 `3001`).
    NotFound,
    /// Isian tidak valid (422 `1001`).
    Validation(Vec<FieldError>),
    /// Status sekarang bukan yang dilihat admin, atau transisi tidak sah dari status sekarang (409 `3005`).
    Conflict,
    /// PostgreSQL tidak tersedia (503 `9003`).
    Database,
    /// Galat tak terduga (500 `9001`); sumber hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for MonitoringError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::PayloadTooLarge => f.write_str("permintaan terlalu besar"),
            Self::Forbidden => f.write_str("tidak diizinkan"),
            Self::NotFound => f.write_str("rekanan tidak ditemukan"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::Conflict => f.write_str("status integrasi sudah berubah"),
            Self::Database => f.write_str("database tidak tersedia"),
            Self::Internal(w) => write!(f, "galat internal: {w}"),
        }
    }
}

impl std::error::Error for MonitoringError {}

impl ApiError for MonitoringError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::Forbidden => codes::FORBIDDEN,
            Self::NotFound => codes::NOT_FOUND,
            Self::Validation(_) => codes::INVALID,
            Self::Conflict => codes::STATUS_CONFLICT,
            Self::Database => codes::UNAVAILABLE,
            Self::Internal(_) => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(e) => e,
            _ => &[],
        }
    }
}

fn from_repo(e: RepoError) -> MonitoringError {
    match e {
        RepoError::Unavailable => MonitoringError::Database,
        RepoError::Database => MonitoringError::Internal("integration_health"),
    }
}

fn from_catalog(e: CatalogError) -> MonitoringError {
    match e {
        CatalogError::Database => MonitoringError::Database,
        _ => MonitoringError::Internal("partner_integration"),
    }
}

fn audited<T>(r: Result<T, AuditedTxError<MonitoringError>>) -> Result<T, MonitoringError> {
    r.map_err(|e| match e {
        AuditedTxError::Work(w) => w,
        AuditedTxError::Audit(_) => MonitoringError::Internal("audit"),
        AuditedTxError::Database { .. } => MonitoringError::Database,
    })
}

/// Pertahanan berlapis di use case (middleware kebijakan sudah menolak sub-peran lain).
fn gate(principal: &Principal, route: &str) -> Result<(), MonitoringError> {
    if ROLES.iter().any(|r| principal.has_sub_role(*r)) {
        Ok(())
    } else {
        security::access_denied(
            Some(principal.account_id()),
            route,
            AccessDenial::RoleNotAllowed,
        );
        Err(MonitoringError::Forbidden)
    }
}

fn code(v: &str) -> Result<Code, MonitoringError> {
    Code::new(v).map_err(|_| MonitoringError::Internal("audit_code"))
}

fn status_value(s: IntegrationStatus) -> Result<Value, MonitoringError> {
    Value::code(s.as_str()).map_err(|_| MonitoringError::Internal("audit_value"))
}

fn admin_actor(principal: &Principal) -> Result<Actor, MonitoringError> {
    let roles = principal
        .sub_roles()
        .iter()
        .map(|r| code(r.as_str()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Actor::account(
        principal.account_id(),
        code(principal.account_type().as_str())?,
        roles,
    ))
}

fn admin_context(principal: &Principal) -> Result<AuditContext, MonitoringError> {
    let ip = principal
        .client_ip()
        .ok_or(MonitoringError::Internal("client_ip"))?;
    Ok(AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    ))
}

/// E-10 perubahan status integrasi `from` → `to` rekanan `partner_id`.
fn status_event(
    action: &str,
    actor: Actor,
    ctx: &AuditContext,
    partner_id: Uuid,
    from: IntegrationStatus,
    to: IntegrationStatus,
    with_reason: bool,
) -> Result<AuditEvent, MonitoringError> {
    let mut e = AuditEvent::new(
        EventCode::E10,
        code(action)?,
        actor,
        ObjectRef::with_uuid(&PARTNER_INTEGRATION_POLICY, partner_id),
    )
    .outcome(Outcome::success())
    .context(ctx)
    .tenant(partner_id)
    .change(FieldChange::new(
        "integration_status",
        Some(status_value(from)?),
        Some(status_value(to)?),
    ));
    if with_reason {
        e = e.change(FieldChange::changed("integration_status_reason"));
    }
    Ok(e)
}

// ---------------------------------------------------------------- baca

/// Satu rekanan di pemantauan.
#[derive(Debug, Clone)]
pub(super) struct MonitorRow {
    pub(super) partner: PartnerIntegrationRow,
    pub(super) status: IntegrationStatus,
    pub(super) health: Option<HealthRow>,
    pub(super) errors_24h: i64,
}

/// Layar pemantauan (US-1405 AC1, AC3).
pub(super) struct MonitorView {
    pub(super) as_of: OffsetDateTime,
    pub(super) rows: Vec<MonitorRow>,
    pub(super) integrated: IntegratedPartnerCounts,
}

/// Detail satu rekanan.
pub(super) struct MonitorDetail {
    pub(super) as_of: OffsetDateTime,
    pub(super) row: MonitorRow,
    pub(super) recent_errors: Vec<ErrorRow>,
}

fn parse_status(r: &PartnerIntegrationRow) -> Result<IntegrationStatus, MonitoringError> {
    IntegrationStatus::parse(&r.integration_status)
        .ok_or(MonitoringError::Internal("integration_status_corrupt"))
}

async fn health_map(
    pool: &PgPool,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, HealthRow>, MonitoringError> {
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| MonitoringError::Database)?;
    Ok(health_repo::health_of(&mut conn, ids)
        .await
        .map_err(from_repo)?
        .into_iter()
        .map(|h| (h.partner_id, h))
        .collect())
}

async fn monitor_rows(
    pool: &PgPool,
    now: OffsetDateTime,
    partners: Vec<PartnerIntegrationRow>,
) -> Result<Vec<MonitorRow>, MonitoringError> {
    let ids: Vec<Uuid> = partners.iter().map(|p| p.id).collect();
    let health = health_map(pool, &ids).await?;
    let errors: HashMap<Uuid, i64> =
        health_repo::error_counts_since(pool, &ids, now - ERROR_WINDOW)
            .await
            .map_err(from_repo)?
            .into_iter()
            .collect();
    partners
        .into_iter()
        .map(|p| {
            Ok(MonitorRow {
                status: parse_status(&p)?,
                health: health.get(&p.id).copied(),
                errors_24h: errors.get(&p.id).copied().unwrap_or(0),
                partner: p,
            })
        })
        .collect()
}

/// Semua rekanan tidak terhapus dengan status, sinkron terakhir berhasil, galat 24 jam, dan hitungan KPI-03/KPI-04.
pub(super) async fn list(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
) -> Result<MonitorView, MonitoringError> {
    gate(principal, LIST_ROUTE)?;
    let now = clock.now();
    let partners = catalog::partner_integration_rows(pool)
        .await
        .map_err(from_catalog)?;
    let rows = monitor_rows(pool, now, partners).await?;
    let integrated = catalog::integrated_partner_counts(pool, None)
        .await
        .map_err(from_catalog)?;
    Ok(MonitorView {
        as_of: now,
        rows,
        integrated,
    })
}

/// Detail satu rekanan dengan galat terbaru (tanpa isi pesan).
pub(super) async fn detail(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    partner_id: Uuid,
) -> Result<MonitorDetail, MonitoringError> {
    gate(principal, DETAIL_ROUTE)?;
    load_detail(pool, clock.now(), partner_id).await
}

async fn load_detail(
    pool: &PgPool,
    now: OffsetDateTime,
    partner_id: Uuid,
) -> Result<MonitorDetail, MonitoringError> {
    let partner = {
        let mut conn = pool
            .acquire()
            .await
            .map_err(|_| MonitoringError::Database)?;
        catalog::partner_integration_row(&mut conn, partner_id, false)
            .await
            .map_err(from_catalog)?
            .ok_or(MonitoringError::NotFound)?
    };
    let row = monitor_rows(pool, now, vec![partner])
        .await?
        .pop()
        .ok_or(MonitoringError::Internal("monitor_row"))?;
    let recent_errors = health_repo::recent_errors(pool, partner_id, RECENT_ERRORS)
        .await
        .map_err(from_repo)?;
    Ok(MonitorDetail {
        as_of: now,
        row,
        recent_errors,
    })
}

// ---------------------------------------------------------------- ubah status oleh admin

/// Isian ubah status yang sudah divalidasi.
#[derive(Debug, Clone)]
pub(super) struct StatusInput {
    pub(super) to: IntegrationStatus,
    pub(super) expected: IntegrationStatus,
    pub(super) reason: String,
}

fn field(name: &str, code: &str, message: &str) -> FieldError {
    FieldError::new(name, code, message)
}

/// Validasi isian mentah (status dari enum DTO; alasan dipangkas, wajib, maksimal 500 karakter).
pub(super) fn status_input(
    to: IntegrationStatus,
    expected: IntegrationStatus,
    raw_reason: &str,
) -> Result<StatusInput, MonitoringError> {
    let mut errors = Vec::new();
    if !matches!(
        to,
        IntegrationStatus::Testing | IntegrationStatus::Active | IntegrationStatus::Inactive
    ) {
        errors.push(field(
            "status",
            "not_allowed",
            "Pilih Uji, Aktif, atau Nonaktif",
        ));
    }
    let reason = raw_reason.trim();
    if reason.is_empty() {
        errors.push(field("reason", "required", "Tulis alasan perubahan status"));
    } else if reason.chars().count() > REASON_MAX_CHARS {
        errors.push(field(
            "reason",
            "too_long",
            "Alasan paling banyak 500 karakter",
        ));
    } else if reason.chars().any(|c| c.is_control() && c != '\n') {
        errors.push(field(
            "reason",
            "invalid_format",
            "Alasan memuat karakter yang tidak diizinkan",
        ));
    }
    if errors.is_empty() {
        Ok(StatusInput {
            to,
            expected,
            reason: reason.to_string(),
        })
    } else {
        Err(MonitoringError::Validation(errors))
    }
}

/// Mengubah status integrasi rekanan (US-1405 AC1, US-1402 AC2). Kunci baris rekanan; status sekarang harus sama dengan
/// `expected` dan transisi harus sah (selain itu `409 3005` tanpa efek). E-10 tanpa teks alasan. Membalas detail terbaru.
pub(super) async fn change_status(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    partner_id: Uuid,
    input: StatusInput,
) -> Result<MonitorDetail, MonitoringError> {
    gate(principal, STATUS_ROUTE)?;
    let actor = admin_actor(principal)?;
    let ctx = admin_context(principal)?;
    let me = principal.account_id();
    let now = clock.now();
    let StatusInput {
        to,
        expected,
        reason,
    } = input;
    let r = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let current = catalog::partner_integration_row(conn, partner_id, true)
                .await
                .map_err(from_catalog)?
                .ok_or(MonitoringError::NotFound)?;
            let from = parse_status(&current)?;
            if from != expected || !from.admin_may_set(to) {
                return Err(MonitoringError::Conflict);
            }
            let changed = catalog::set_partner_integration_status(
                conn,
                &IntegrationStatusChange {
                    partner_id,
                    from: from.as_str(),
                    to: to.as_str(),
                    reason: Some(&reason),
                    actor: Some(me),
                    at: now,
                },
            )
            .await
            .map_err(from_catalog)?;
            if !changed {
                return Err(MonitoringError::Conflict);
            }
            let ev = status_event(
                "partner_integration_status_changed",
                actor,
                &ctx,
                partner_id,
                from,
                to,
                true,
            )?;
            Ok::<_, MonitoringError>(((from, to), vec![ev]))
        })
    })
    .await;
    let (from, to) = audited(r)?;
    tracing::info!(
        partner_id = %partner_id,
        from = from.as_str(),
        to = to.as_str(),
        "partner_integration_status_changed"
    );
    load_detail(pool, now, partner_id).await
}

// ---------------------------------------------------------------- Beranda

/// Ringkasan rekanan Terganggu untuk Beranda staf (antrean "Integrasi terganggu"): jumlah dan sejak kapan yang paling
/// lama. `None` bila pemanggil bukan Super Admin atau Verifikator (sub-peran rute pemantauan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisruptedPartnerStats {
    /// Jumlah rekanan berstatus integrasi Terganggu.
    pub waiting: i64,
    /// Waktu rekanan Terganggu terlama berubah status.
    pub oldest_since: Option<OffsetDateTime>,
}

/// Lihat [`DisruptedPartnerStats`].
pub(super) async fn disrupted_stats(
    pool: &PgPool,
    principal: &Principal,
) -> Result<Option<DisruptedPartnerStats>, MonitoringError> {
    if !ROLES.iter().any(|r| principal.has_sub_role(*r)) {
        return Ok(None);
    }
    let rows = catalog::partners_in_integration_status(pool, IntegrationStatus::Disrupted.as_str())
        .await
        .map_err(from_catalog)?;
    Ok(Some(DisruptedPartnerStats {
        waiting: i64::try_from(rows.len()).unwrap_or(i64::MAX),
        oldest_since: rows.first().map(|(_, at)| *at),
    }))
}

// ---------------------------------------------------------------- pekerja penanda Terganggu dan pemulihan

/// Pengaturan pekerja (angka teknis, bukan parameter bisnis).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HealthSweepSettings {
    /// Jeda antar-putaran: status Terganggu dapat terlambat paling lama selama jeda ini setelah 30 menit.
    pub interval: std::time::Duration,
    /// Kandidat paling banyak per putaran.
    pub batch: i64,
}

impl HealthSweepSettings {
    /// Satu putaran per 30 detik, 200 rekanan per putaran.
    pub const DEFAULT: Self = Self {
        interval: std::time::Duration::from_secs(30),
        batch: 200,
    };
}

/// Hasil satu putaran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HealthSweepReport {
    /// Aktif → Terganggu.
    pub disrupted: usize,
    /// Terganggu → Aktif.
    pub recovered: usize,
    /// Gagal diproses (dicoba lagi putaran berikutnya).
    pub failed: usize,
}

/// Rekanan Aktif dengan rentetan gagal sudah [`DISRUPTED_AFTER`] (dihitung dari yang lebih akhir antara awal rentetan
/// dan waktu status menjadi Aktif).
pub(super) fn should_disrupt(
    status: IntegrationStatus,
    status_changed_at: OffsetDateTime,
    health: Option<&HealthRow>,
    now: OffsetDateTime,
) -> bool {
    let Some(since) = health.and_then(|h| h.failing_since) else {
        return false;
    };
    status == IntegrationStatus::Active && since.max(status_changed_at) <= now - DISRUPTED_AFTER
}

/// Rekanan Terganggu yang punya pesan berhasil setelah menjadi Terganggu dan tidak lagi dalam rentetan gagal.
pub(super) fn should_recover(
    status: IntegrationStatus,
    status_changed_at: OffsetDateTime,
    health: Option<&HealthRow>,
) -> bool {
    let Some(h) = health else {
        return false;
    };
    status == IntegrationStatus::Disrupted
        && h.failing_since.is_none()
        && h.last_success_at.is_some_and(|s| s > status_changed_at)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SystemChange {
    Disrupt,
    Recover,
}

/// Satu rekanan, satu transaksi beraudit (pelaku sistem). `Ok(true)` = status berubah.
async fn system_change(
    pool: &PgPool,
    clock: &dyn Clock,
    partner_id: Uuid,
    kind: SystemChange,
) -> Result<bool, MonitoringError> {
    let now = clock.now();
    let ctx = AuditContext::new(
        CorrelationId::new(),
        Source::component(SourceComponent::Worker),
    );
    let r = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let Some(p) = catalog::partner_integration_row(conn, partner_id, true)
                .await
                .map_err(from_catalog)?
            else {
                return Ok((false, Vec::new()));
            };
            let status = parse_status(&p)?;
            let health = health_repo::health_of(conn, &[partner_id])
                .await
                .map_err(from_repo)?
                .pop();
            let (eligible, to, action) = match kind {
                SystemChange::Disrupt => (
                    should_disrupt(
                        status,
                        p.integration_status_changed_at,
                        health.as_ref(),
                        now,
                    ),
                    IntegrationStatus::Disrupted,
                    "partner_integration_disrupted",
                ),
                SystemChange::Recover => (
                    should_recover(status, p.integration_status_changed_at, health.as_ref()),
                    IntegrationStatus::Active,
                    "partner_integration_recovered",
                ),
            };
            if !eligible {
                return Ok((false, Vec::new()));
            }
            let changed = catalog::set_partner_integration_status(
                conn,
                &IntegrationStatusChange {
                    partner_id,
                    from: status.as_str(),
                    to: to.as_str(),
                    reason: None,
                    actor: None,
                    at: now,
                },
            )
            .await
            .map_err(from_catalog)?;
            if !changed {
                return Ok((false, Vec::new()));
            }
            let ev = status_event(action, Actor::system(), &ctx, partner_id, status, to, false)?;
            Ok::<_, MonitoringError>((true, vec![ev]))
        })
    })
    .await;
    audited(r)
}

fn tally(
    report: &mut HealthSweepReport,
    kind: SystemChange,
    id: Uuid,
    r: Result<bool, MonitoringError>,
) {
    match r {
        Ok(true) if kind == SystemChange::Disrupt => {
            // Peringatan operasional (ADR-010 butir 3, NFR-INT-03): hanya ID rekanan.
            tracing::warn!(partner_id = %id, "partner_integration_disrupted");
            report.disrupted += 1;
        }
        Ok(true) => {
            tracing::info!(partner_id = %id, "partner_integration_recovered");
            report.recovered += 1;
        }
        Ok(false) => {}
        Err(e) => {
            tracing::warn!(partner_id = %id, error = %e, "partner_integration_sweep_failed");
            report.failed += 1;
        }
    }
}

/// Satu putaran pada jam `clock`. Galat hanya untuk kegagalan membaca kandidat; kegagalan satu rekanan dicatat di
/// [`HealthSweepReport::failed`] dan dicoba lagi putaran berikutnya.
pub async fn sweep_integration_health(
    pool: &PgPool,
    clock: &dyn Clock,
    settings: HealthSweepSettings,
) -> Result<HealthSweepReport, MonitoringError> {
    let mut report = HealthSweepReport::default();
    let now = clock.now();
    let batch = settings.batch.max(1);
    let active: Vec<Uuid> =
        catalog::partners_in_integration_status(pool, IntegrationStatus::Active.as_str())
            .await
            .map_err(from_catalog)?
            .into_iter()
            .map(|(id, _)| id)
            .collect();
    for id in health_repo::failing_since_before(pool, &active, now - DISRUPTED_AFTER, batch)
        .await
        .map_err(from_repo)?
    {
        let r = system_change(pool, clock, id, SystemChange::Disrupt).await;
        tally(&mut report, SystemChange::Disrupt, id, r);
    }
    let disrupted =
        catalog::partners_in_integration_status(pool, IntegrationStatus::Disrupted.as_str())
            .await
            .map_err(from_catalog)?;
    let ids: Vec<Uuid> = disrupted
        .iter()
        .take(usize::try_from(batch).unwrap_or(usize::MAX))
        .map(|(id, _)| *id)
        .collect();
    let health = health_map(pool, &ids).await?;
    for (id, changed_at) in disrupted.into_iter().filter(|(id, _)| ids.contains(id)) {
        if should_recover(IntegrationStatus::Disrupted, changed_at, health.get(&id)) {
            let r = system_change(pool, clock, id, SystemChange::Recover).await;
            tally(&mut report, SystemChange::Recover, id, r);
        }
    }
    Ok(report)
}

/// Perulangan pekerja sampai proses berhenti; galat putaran hanya dicatat. Aman dijalankan semua instans worker:
/// setiap perubahan mengunci baris rekanan dan memeriksa ulang syaratnya di bawah kunci.
pub async fn run_integration_health_sweep(
    pool: PgPool,
    clock: Arc<dyn Clock>,
    settings: HealthSweepSettings,
) {
    loop {
        match sweep_integration_health(&pool, clock.as_ref(), settings).await {
            Ok(r) if r.disrupted > 0 || r.recovered > 0 || r.failed > 0 => {
                tracing::info!(
                    disrupted = r.disrupted,
                    recovered = r.recovered,
                    failed = r.failed,
                    "partner_integration_sweep_round"
                );
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "partner_integration_sweep_round_failed"),
        }
        tokio::time::sleep(settings.interval).await;
    }
}

// ---------------------------------------------------------------- pencatat kesehatan (dipanggil gateway)

/// Mencatat pesan rekanan yang berhasil di luar transaksi bisnis; gagal mencatat hanya ditulis ke log.
pub(super) async fn note_success(pool: &PgPool, partner_id: Uuid, at: OffsetDateTime) {
    let r = match pool.acquire().await {
        Ok(mut c) => health_repo::record_success(&mut c, partner_id, at).await,
        Err(_) => Err(RepoError::Unavailable),
    };
    if r.is_err() {
        tracing::warn!(partner_id = %partner_id, "partner_integration_health_write_failed");
    }
}

/// Mencatat pesan rekanan yang gagal di luar transaksi bisnis; gagal mencatat hanya ditulis ke log.
pub(super) async fn note_failure(pool: &PgPool, partner_id: Uuid, at: OffsetDateTime) {
    let r = match pool.acquire().await {
        Ok(mut c) => health_repo::record_failure(&mut c, partner_id, at).await,
        Err(_) => Err(RepoError::Unavailable),
    };
    if r.is_err() {
        tracing::warn!(partner_id = %partner_id, "partner_integration_health_write_failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn health(
        last_success_at: Option<OffsetDateTime>,
        failing_since: Option<OffsetDateTime>,
    ) -> HealthRow {
        HealthRow {
            partner_id: Uuid::nil(),
            last_success_at,
            last_failure_at: failing_since,
            failing_since,
        }
    }

    // trace: US-1405 AC1 (ubah status dengan alasan), D-C09; KEPUTUSAN-2042
    #[test]
    fn admin_may_choose_testing_active_or_inactive_but_never_the_current_one() {
        use IntegrationStatus::*;
        for from in IntegrationStatus::ALL {
            for to in IntegrationStatus::ALL {
                let want = matches!(to, Testing | Active | Inactive) && from != to;
                assert_eq!(from.admin_may_set(to), want, "{from:?} -> {to:?}");
            }
        }
        assert!(!Active.admin_may_set(Disrupted));
        assert!(!Testing.admin_may_set(NotStarted));
    }

    // trace: US-1405 AC2, TC-US-1405-2 (batas 29 dan 30 menit), T-32
    #[test]
    fn active_partner_is_disrupted_after_thirty_minutes_without_success() {
        let now = datetime!(2027-03-01 10:00 UTC);
        let active_since = datetime!(2027-02-01 00:00 UTC);
        let at_29 = health(None, Some(now - Duration::minutes(29)));
        let at_30 = health(None, Some(now - Duration::minutes(30)));
        assert!(!should_disrupt(
            IntegrationStatus::Active,
            active_since,
            Some(&at_29),
            now
        ));
        assert!(should_disrupt(
            IntegrationStatus::Active,
            active_since,
            Some(&at_30),
            now
        ));
        assert!(!should_disrupt(
            IntegrationStatus::Active,
            active_since,
            None,
            now
        ));
        assert!(!should_disrupt(
            IntegrationStatus::Active,
            active_since,
            Some(&health(Some(now), None)),
            now
        ));
        for other in [
            IntegrationStatus::NotStarted,
            IntegrationStatus::Testing,
            IntegrationStatus::Disrupted,
            IntegrationStatus::Inactive,
        ] {
            assert!(!should_disrupt(other, active_since, Some(&at_30), now));
        }
        // Diaktifkan ulang admin 10 menit lalu: 30 menit dihitung sejak status Aktif.
        let reactivated = now - Duration::minutes(10);
        assert!(!should_disrupt(
            IntegrationStatus::Active,
            reactivated,
            Some(&at_30),
            now
        ));
    }

    // trace: US-1405 AC2; KEPUTUSAN-2041 (pulih otomatis)
    #[test]
    fn disrupted_partner_recovers_only_after_a_later_success_and_no_failing_streak() {
        let changed = datetime!(2027-03-01 10:00 UTC);
        let after = changed + Duration::minutes(1);
        let before = changed - Duration::minutes(1);
        let d = IntegrationStatus::Disrupted;
        assert!(should_recover(d, changed, Some(&health(Some(after), None))));
        assert!(!should_recover(
            d,
            changed,
            Some(&health(Some(before), None))
        ));
        assert!(!should_recover(
            d,
            changed,
            Some(&health(Some(after), Some(after)))
        ));
        assert!(!should_recover(d, changed, None));
        assert!(!should_recover(
            IntegrationStatus::Active,
            changed,
            Some(&health(Some(after), None))
        ));
    }

    // trace: US-1405 AC1 alasan wajib 1-500 karakter; KU-01
    #[test]
    fn status_input_requires_a_trimmed_reason_and_a_selectable_status() {
        use IntegrationStatus::*;
        let ok = status_input(Active, Testing, "  Uji skenario wajib lulus  ").unwrap();
        assert_eq!(ok.reason, "Uji skenario wajib lulus");
        for (to, reason, field_name, code) in [
            (Active, "   ", "reason", "required"),
            (Disrupted, "x", "status", "not_allowed"),
            (NotStarted, "x", "status", "not_allowed"),
            (Inactive, "a\u{7}b", "reason", "invalid_format"),
        ] {
            let Err(MonitoringError::Validation(errs)) = status_input(to, Testing, reason) else {
                panic!("harus ditolak: {to:?}");
            };
            assert!(
                errs.iter().any(|e| e.field == field_name && e.code == code),
                "{to:?} {reason:?}"
            );
        }
        let long = "x".repeat(501);
        assert!(status_input(Inactive, Testing, &long).is_err());
        assert!(status_input(Inactive, Testing, &"x".repeat(500)).is_ok());
    }

    #[test]
    fn audit_policy_is_valid() {
        assert!(PARTNER_INTEGRATION_POLICY.validate().is_ok());
    }
}
