//! Verifikasi tenaga kesehatan oleh Verifikator di Back Office (US-203 AC1-AC4; BR-005, BR-102, AB-51, UP-19; T1:
//! otorisasi ADR-012, berkas identitas dan klinis ADR-018, audit ADR-009). Mengikuti verifikasi perusahaan (US-1902,
//! `corporate/verification.rs`) dan pendaftaran rekanan (US-205).
//!
//! - **Akses**: semua rute berkebijakan `Policy::rs_admin(&[Verifier])` (`review_http.rs`); sub-peran lain termasuk
//!   Super Admin `403` (tercatat middleware), realm lain `401`. [`gate`] memeriksa ulang (pertahanan berlapis). ID yang
//!   tidak ada, terhapus, atau bukan UUID = `404` yang sama.
//! - **Antrean** ([`queue`]): status (bawaan Menunggu verifikasi), profesi, kursor `(created_at, id)` terlama dulu.
//!   Tanpa nomor STR/SIP.
//! - **Detail** ([`detail`], AC1): profil, klinik penaung, dokumen izin (nomor STR/SIP, tanggal berakhir SIP, ada/tidak
//!   berkas), konfirmasi afiliasi, keputusan terakhir, token versi pengajuan. E-05 `health_worker_application_opened`
//!   (subjek = tenaga kesehatan, tenant = klinik) di-commit sebelum detail dikembalikan; gagal mencatat = `500`.
//! - **Berkas** ([`license_document_url`], AC1, AC4): URL unduh berumur pendek lewat modul `platform`
//!   (`FileAccess::Staff` dengan subjek tenaga kesehatan, ADR-018 butir 3): E-05 di-commit sebelum URL terbit. Dokumen
//!   tanpa berkas (`file_id` NULL, berkas menyusul US-202 B2) = `404`.
//! - **Konfirmasi afiliasi** ([`record_affiliation`], AC1): tanggal (tidak setelah hari ini, WIB), cara konfirmasi,
//!   nama petugas klinik; hanya selama Menunggu verifikasi. Pencatatan ulang memperbarui baris yang sama. E-10 (nama
//!   field saja; nama petugas tidak pernah masuk payload).
//! - **Keputusan** ([`approve`], [`reject`], AC1-AC3): satu `in_audited_tx` mengunci baris `health_worker` `FOR UPDATE`,
//!   memeriksa status Menunggu (`3173` bila tidak: keputusan pertama menang, TC-US-203-5), memeriksa token versi
//!   pengajuan yang dilihat (`3174`), lalu untuk persetujuan: konfirmasi afiliasi berlaku (`3170`, AC2), STR dan SIP
//!   berberkas (`3172`), tidak ada dokumen terbuka yang sudah berakhir menurut tanggal WIB (`3171`, BR-102). Penolakan:
//!   kode alasan dari daftar tertutup dan aktif di `reason_code` (`422`). Keputusan tersimpan di
//!   `health_worker_verification_decision`, status pindah, dokumen terbuka disetujui (persetujuan), E-10. Keputusan yang
//!   ditolak aturan tercatat E-10 hasil gagal di transaksi tersendiri ("ditolak dan tercatat").
//! - **AC4**: kanal resmi pemeriksaan keabsahan STR/SIP `[TIDAK DIKETAHUI]` (L-07); pemeriksaan hanya atas berkas yang
//!   diunggah dan konfirmasi klinik. Tidak ada panggilan ke pihak luar.
//! - "Akun menjadi aktif" (AC1) = `verification_status` Disetujui: akun realm `nakes` sudah dibuat dan diaktifkan lewat
//!   tautan aktivasi saat pendaftaran (US-202 B1), dan US-202 AC2 membatasi akun Menunggu/Ditolak lewat status
//!   verifikasi, sehingga tidak ada niat IdP baru. "Siap melayani" setelah tarif diatur klinik (AB-54) di luar cakupan.
//! - Pemberitahuan ke tenaga kesehatan (AC1, AC3 "diberi tahu alasannya"; TD-1003): transaksi keputusan memanggil
//!   `notification::api::notify_practitioner` (email + kotak notifikasi tenaga kesehatan, entitas = baris keputusan).
//!   Isi tanpa kode alasan; keputusan terakhir beserta kode alasannya tersimpan di `health_worker_verification_decision`
//!   dan dibaca di layar status aplikasi tenaga kesehatan (US-202 B2). Gagal menulis pemberitahuan = keputusan batal.
//!
//! Event audit tanpa nama, nomor STR/SIP, atau nama petugas klinik (ADR-009 butir 7, PRD §7.3).

use super::review_domain::{
    self as domain, AffiliationInput, OpenLicense, QueueCursor, REJECTION_CONTEXT, RejectionReason,
    VerificationStatus,
};
use super::review_repo::{
    self as repo, ConfirmationRow, DecisionRow, HealthWorkerRow, LicenseRow, NewConfirmation,
    NewDecision,
};
use crate::modules::catalog::api::{self as catalog, ClinicLabel};
use crate::modules::notification::api::{PractitionerNotificationEvent, notify_practitioner};
use crate::modules::platform::api::{
    self as files, DownloadRequest, DownloadTicket, FileAccess, FileError, FileStorage,
    UploadPurpose,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Subject, Value, in_audited_tx,
};
use authz::{AdminSubRole, Principal};
use envelope::{ApiError, FieldError, Meta, ResponseCode, codes};
use foundation::{Clock, FixedClock, Uuid, new_id};
use observability::security::{self, AccessDenial};
use sqlx::PgPool;
use std::convert::Infallible;
use std::fmt;
use std::net::IpAddr;
use time::OffsetDateTime;

/// Satu-satunya sub-peran yang memverifikasi tenaga kesehatan (US-203 "Sebagai Verifikator", BR-005).
pub(super) const ROLES: &[AdminSubRole] = &[AdminSubRole::Verifier];

const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;
/// Percobaan menulis event hasil gagal di transaksi tersendiri (coding-standards §4.4 butir 3).
const FAILED_AUDIT_ATTEMPTS: usize = 3;

const OPENED_ACTION: &str = "health_worker_application_opened";
const AFFILIATION_ACTION: &str = "health_worker_affiliation_recorded";
const APPROVED_ACTION: &str = "health_worker_verification_approved";
const REJECTED_ACTION: &str = "health_worker_verification_rejected";

/// Kebijakan audit profil tenaga kesehatan: hanya status verifikasi dan kode alasan; nama dan nomor HP tidak terdaftar,
/// sehingga pustaka menolak event yang mencoba mencatatnya.
static HEALTH_WORKER_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "health_worker",
    &[
        FieldRule::value("verification_status"),
        FieldRule::value("reason_code"),
    ],
);

/// Kebijakan audit konfirmasi afiliasi: nama field saja (nama petugas klinik = data pribadi, DD A4.3).
static AFFILIATION_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "health_worker_affiliation_confirmation",
    &[
        FieldRule::value("health_worker_id"),
        FieldRule::name_only("confirmed_on"),
        FieldRule::name_only("confirmation_method"),
        FieldRule::name_only("clinic_officer_name"),
    ],
);

// ---------------------------------------------------------------- galat

/// Galat use case verifikasi tenaga kesehatan (kode terdaftar docs/05-response-codes.md).
#[derive(Debug)]
pub(super) enum ReviewError {
    /// Badan permintaan tidak dapat dibaca (400).
    BadRequest,
    /// Badan bukan `application/json` (415).
    UnsupportedMediaType,
    /// Badan melewati batas ukuran (413).
    PayloadTooLarge,
    /// Pengajuan, dokumen, atau berkas tidak ada (404; ID asing dan terhapus sama).
    NotFound,
    /// Bukan Verifikator walau lolos middleware (403, pertahanan berlapis).
    Forbidden,
    /// Masukan tidak valid (422).
    Validation(Vec<FieldError>),
    /// Pengajuan tidak lagi Menunggu verifikasi (409 `3173`; keputusan pertama menang).
    AlreadyDecided,
    /// Dokumen pengajuan berubah sejak dibuka (409 `3174`).
    ApplicationChanged,
    /// Konfirmasi afiliasi klinik belum dicatat untuk pengajuan ini (409 `3170`, US-203 AC2).
    AffiliationNotRecorded,
    /// Ada STR/SIP yang sudah berakhir (409 `3171`, BR-102).
    LicenseExpired,
    /// STR atau SIP belum berberkas (409 `3172`, US-203 AC1 "pengajuan lengkap").
    DocumentsIncomplete,
    /// Galat berkas (pemetaan modul `platform`).
    File(FileError),
    /// Database tidak tersedia (503).
    Database,
    /// Galat tak terduga (500); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for ReviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::PayloadTooLarge => f.write_str("permintaan terlalu besar"),
            Self::NotFound => f.write_str("data tidak ditemukan"),
            Self::Forbidden => f.write_str("tidak diizinkan"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::AlreadyDecided => f.write_str("pengajuan sudah diputuskan"),
            Self::ApplicationChanged => f.write_str("pengajuan berubah"),
            Self::AffiliationNotRecorded => f.write_str("konfirmasi afiliasi belum dicatat"),
            Self::LicenseExpired => f.write_str("izin sudah berakhir"),
            Self::DocumentsIncomplete => f.write_str("dokumen belum lengkap"),
            Self::File(e) => write!(f, "berkas: {e}"),
            Self::Database => f.write_str("database tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for ReviewError {}

impl ApiError for ReviewError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::NotFound => codes::NOT_FOUND,
            Self::Forbidden => codes::FORBIDDEN,
            Self::Validation(_) => codes::INVALID,
            Self::AlreadyDecided => codes::HEALTH_WORKER_ALREADY_DECIDED,
            Self::ApplicationChanged => codes::HEALTH_WORKER_APPLICATION_CHANGED,
            Self::AffiliationNotRecorded => codes::HEALTH_WORKER_AFFILIATION_NOT_RECORDED,
            Self::LicenseExpired => codes::HEALTH_WORKER_LICENSE_EXPIRED,
            Self::DocumentsIncomplete => codes::HEALTH_WORKER_DOCUMENTS_INCOMPLETE,
            Self::File(e) => e.response_code(),
            Self::Database => codes::UNAVAILABLE,
            Self::Internal(_) => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(e) => e,
            Self::File(e) => e.field_errors(),
            _ => &[],
        }
    }
}

/// Pesan database tidak diteruskan ke log maupun respons (dapat memuat isi baris, TD-03).
impl From<sqlx::Error> for ReviewError {
    fn from(_: sqlx::Error) -> Self {
        Self::Database
    }
}

impl ReviewError {
    /// Kode alasan E-10 hasil gagal untuk keputusan yang ditolak aturan; `None` = tidak dicatat sebagai keputusan kalah.
    fn lost_decision_reason(&self) -> Option<&'static str> {
        match self {
            Self::AlreadyDecided => Some("already_decided"),
            Self::ApplicationChanged => Some("application_changed"),
            Self::AffiliationNotRecorded => Some("affiliation_not_recorded"),
            Self::LicenseExpired => Some("license_expired"),
            Self::DocumentsIncomplete => Some("documents_incomplete"),
            _ => None,
        }
    }
}

fn audited<T>(r: Result<T, AuditedTxError<ReviewError>>) -> Result<T, ReviewError> {
    r.map_err(|e| match e {
        AuditedTxError::Work(w) => w,
        AuditedTxError::Audit(_) => ReviewError::Internal("audit"),
        AuditedTxError::Database { .. } => ReviewError::Database,
    })
}

fn corrupt<T>(v: Option<T>) -> Result<T, ReviewError> {
    v.ok_or(ReviewError::Internal("corrupt_row"))
}

// ---------------------------------------------------------------- penjaga dan audit

/// Pertahanan berlapis (T1): middleware sudah menolak sub-peran selain Verifikator. Gagal = `403` `2003` yang sama.
fn gate(principal: &Principal, route: &str) -> Result<(), ReviewError> {
    if ROLES.iter().any(|r| principal.has_sub_role(*r)) {
        Ok(())
    } else {
        security::access_denied(
            Some(principal.account_id()),
            route,
            AccessDenial::RoleNotAllowed,
        );
        Err(ReviewError::Forbidden)
    }
}

/// IP klien wajib (TD-22, gagal-tertutup): tanpa IP event audit aksi pengguna tidak dapat ditulis.
fn client_ip(principal: &Principal, route: &str) -> Result<IpAddr, ReviewError> {
    principal.client_ip().ok_or_else(|| {
        tracing::error!(route = route, "client_ip_missing");
        ReviewError::Internal("client_ip_missing")
    })
}

fn context(principal: &Principal, route: &str) -> Result<AuditContext, ReviewError> {
    Ok(AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(client_ip(principal, route)?),
    ))
}

fn actor(principal: &Principal) -> Result<Actor, ReviewError> {
    let code = |v: &str| Code::new(v).map_err(|_| ReviewError::Internal("actor"));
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

fn code_value(v: &str) -> Result<Value, ReviewError> {
    Value::code(v).map_err(|_| ReviewError::Internal("audit_value"))
}

/// Event atas data tenaga kesehatan: subjek = tenaga kesehatan, tenant = klinik penaung.
#[allow(clippy::too_many_arguments)] // satu titik pembuatan event; semua argumen wajib
fn event(
    code: EventCode,
    action: &str,
    actor: &Actor,
    policy: &'static ObjectPolicy,
    object_id: Uuid,
    health_worker_id: Uuid,
    partner_id: Uuid,
    changes: Vec<FieldChange>,
    outcome: Outcome,
    ctx: &AuditContext,
) -> Result<AuditEvent, ReviewError> {
    let action = Code::new(action).map_err(|_| ReviewError::Internal("audit_action"))?;
    let mut e = AuditEvent::new(
        code,
        action,
        actor.clone(),
        ObjectRef::with_uuid(policy, object_id),
    )
    .subject(Subject::health_worker(health_worker_id))
    .tenant(partner_id)
    .outcome(outcome)
    .context(ctx);
    for c in changes {
        e = e.change(c);
    }
    Ok(e)
}

/// Menulis event di transaksinya sendiri (tanpa perubahan data).
async fn write_event(
    pool: &PgPool,
    clock: &dyn Clock,
    ev: AuditEvent,
) -> Result<(), AuditedTxError<Infallible>> {
    in_audited_tx(pool, clock, move |_conn| {
        Box::pin(async move { Ok::<_, Infallible>(((), vec![ev])) })
    })
    .await
}

/// Event hasil gagal di transaksi tersendiri, dicoba ulang; kegagalan tidak mengubah jawaban (§4.4 butir 3).
async fn record_failed(pool: &PgPool, clock: &dyn Clock, ev: AuditEvent) {
    for attempt in 1..=FAILED_AUDIT_ATTEMPTS {
        match write_event(pool, clock, ev.clone()).await {
            Ok(()) => return,
            Err(_) if attempt < FAILED_AUDIT_ATTEMPTS => {}
            Err(_) => tracing::error!("failed_outcome_audit_not_written"),
        }
    }
}

// ---------------------------------------------------------------- dependensi dan tampilan

/// Dependensi use case.
pub(super) struct ReviewDeps<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: &'a dyn Clock,
    pub(super) files: &'a FileStorage,
}

/// Klinik penaung untuk tampilan.
pub(super) struct ClinicView {
    pub(super) partner_id: Uuid,
    pub(super) display_name: Option<String>,
    pub(super) city_name: Option<String>,
    pub(super) active: bool,
}

fn clinic_view(partner_id: Uuid, labels: &[ClinicLabel]) -> ClinicView {
    match labels.iter().find(|l| l.id == partner_id) {
        Some(l) => ClinicView {
            partner_id,
            display_name: Some(l.display_name.clone()),
            city_name: Some(l.city_name.clone()),
            active: l.selectable,
        },
        None => ClinicView {
            partner_id,
            display_name: None,
            city_name: None,
            active: false,
        },
    }
}

async fn clinics(pool: &PgPool, ids: &[Uuid]) -> Result<Vec<ClinicLabel>, ReviewError> {
    catalog::clinic_labels(pool, ids)
        .await
        .map_err(|_| ReviewError::Database)
}

/// Satu item antrean.
pub(super) struct QueueItem {
    pub(super) row: repo::QueueRow,
    pub(super) clinic: ClinicView,
}

/// Filter antrean.
pub(super) struct QueueFilter<'a> {
    pub(super) status: VerificationStatus,
    pub(super) profession: Option<&'a str>,
    pub(super) cursor: Option<&'a str>,
    pub(super) limit: Option<i64>,
}

/// Detail pengajuan.
pub(super) struct ApplicationDetail {
    pub(super) health_worker: HealthWorkerRow,
    pub(super) clinic: ClinicView,
    pub(super) licenses: Vec<LicenseRow>,
    pub(super) confirmation: Option<ConfirmationRow>,
    pub(super) last_decision: Option<DecisionRow>,
    pub(super) documents_version: String,
    pub(super) documents_complete: bool,
    pub(super) license_expired: bool,
    /// Tanggal WIB hari ini menurut jam server (penanda `expired` per dokumen).
    pub(super) today_wib: time::Date,
}

/// Hasil keputusan.
pub(super) struct DecisionOutcome {
    pub(super) health_worker_id: Uuid,
    pub(super) status: VerificationStatus,
    pub(super) reason: Option<RejectionReason>,
    pub(super) decided_at: OffsetDateTime,
}

/// Konfirmasi yang tersimpan.
pub(super) struct RecordedAffiliation {
    pub(super) health_worker_id: Uuid,
    pub(super) recorded_at: OffsetDateTime,
}

/// Alasan penolakan aktif.
pub(super) struct ReasonView {
    pub(super) code: &'static str,
    pub(super) label: String,
}

// ---------------------------------------------------------------- baca

fn page_size(limit: Option<i64>) -> Result<i64, ReviewError> {
    match limit {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => Ok(n),
        Some(_) => Err(ReviewError::Validation(vec![FieldError::new(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 100",
        )])),
    }
}

/// Antrean pengajuan (status bawaan Menunggu verifikasi), terlama lebih dulu.
pub(super) async fn queue(
    d: &ReviewDeps<'_>,
    principal: &Principal,
    route: &str,
    f: QueueFilter<'_>,
) -> Result<(Vec<QueueItem>, Meta), ReviewError> {
    gate(principal, route)?;
    let limit = page_size(f.limit)?;
    let cursor = match f.cursor {
        None => None,
        Some(c) => Some(QueueCursor::parse(c).ok_or_else(|| {
            ReviewError::Validation(vec![FieldError::new(
                "cursor",
                "invalid_format",
                "Cursor tidak valid",
            )])
        })?),
    };
    let mut rows = repo::queue(
        d.pool,
        f.status.as_str(),
        f.profession,
        cursor.map(|c| c.created_at),
        cursor.map(|c| c.id),
        limit.saturating_add(1),
    )
    .await?;
    let has_more = i64::try_from(rows.len()).map_or(true, |n| n > limit);
    rows.truncate(usize::try_from(limit).map_err(|_| ReviewError::Internal("limit"))?);
    let next_cursor = if has_more {
        rows.last().map(|r| {
            QueueCursor {
                created_at: r.created_at,
                id: r.id,
            }
            .encode()
        })
    } else {
        None
    };
    let mut ids: Vec<Uuid> = rows.iter().map(|r| r.partner_id).collect();
    ids.sort();
    ids.dedup();
    let labels = clinics(d.pool, &ids).await?;
    let items = rows
        .into_iter()
        .map(|row| QueueItem {
            clinic: clinic_view(row.partner_id, &labels),
            row,
        })
        .collect();
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// Detail pengajuan (AC1). E-05 di-commit sebelum data dikembalikan; tidak ada = `404` tanpa event.
pub(super) async fn detail(
    d: &ReviewDeps<'_>,
    principal: &Principal,
    route: &str,
    health_worker_id: Uuid,
) -> Result<ApplicationDetail, ReviewError> {
    gate(principal, route)?;
    let ctx = context(principal, route)?;
    let mut conn = d.pool.acquire().await?;
    let hw = repo::health_worker(&mut conn, health_worker_id)
        .await?
        .ok_or(ReviewError::NotFound)?;
    let licenses = repo::open_licenses(&mut conn, health_worker_id).await?;
    let confirmation = repo::live_confirmation(&mut conn, health_worker_id).await?;
    let last_decision = repo::last_decision(&mut conn, health_worker_id).await?;
    drop(conn);
    let labels = clinics(d.pool, &[hw.partner_id]).await?;
    let open: Vec<OpenLicense> = licenses.iter().map(LicenseRow::open).collect();
    let opened = event(
        EventCode::E05,
        OPENED_ACTION,
        &actor(principal)?,
        &HEALTH_WORKER_POLICY,
        hw.id,
        hw.id,
        hw.partner_id,
        vec![],
        Outcome::success(),
        &ctx,
    )?;
    write_event(d.pool, d.clock, opened)
        .await
        .map_err(|e| match e {
            AuditedTxError::Work(never) => match never {},
            AuditedTxError::Audit(_) => ReviewError::Internal("audit"),
            AuditedTxError::Database { .. } => ReviewError::Database,
        })?;
    Ok(ApplicationDetail {
        clinic: clinic_view(hw.partner_id, &labels),
        documents_version: domain::documents_version(&open),
        documents_complete: domain::documents_complete(&open),
        license_expired: domain::any_expired(&open, d.clock.now()),
        today_wib: domain::wib_date(d.clock.now()),
        health_worker: hw,
        licenses,
        confirmation,
        last_decision,
    })
}

/// URL unduh berkas dokumen izin (AC1). E-05 (subjek tenaga kesehatan) di-commit sebelum URL terbit.
pub(super) async fn license_document_url(
    d: &ReviewDeps<'_>,
    principal: &Principal,
    route: &str,
    license_id: Uuid,
) -> Result<DownloadTicket, ReviewError> {
    gate(principal, route)?;
    let ctx = context(principal, route)?;
    let (stored_file_id, health_worker_id, _partner_id) = repo::license_file(d.pool, license_id)
        .await?
        .ok_or(ReviewError::NotFound)?;
    files::issue_download_url(
        d.pool,
        d.clock,
        d.files,
        principal,
        &ctx,
        DownloadRequest {
            stored_file_id,
            purpose: UploadPurpose::HealthWorkerLicenseDocument,
            route,
            access: FileAccess::Staff {
                roles: ROLES,
                subject: Subject::health_worker(health_worker_id),
            },
        },
    )
    .await
    .map_err(ReviewError::File)
}

/// Alasan penolakan aktif (migrasi data, daftar draf), hanya kode yang dikenal domain.
pub(super) async fn rejection_reasons(
    d: &ReviewDeps<'_>,
    principal: &Principal,
    route: &str,
) -> Result<Vec<ReasonView>, ReviewError> {
    gate(principal, route)?;
    let mut conn = d.pool.acquire().await?;
    let rows = files::active_reason_codes(&mut conn, REJECTION_CONTEXT)
        .await
        .map_err(|_| ReviewError::Database)?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            RejectionReason::parse(&r.code).map(|c| ReasonView {
                code: c.as_str(),
                label: r.label,
            })
        })
        .collect())
}

// ---------------------------------------------------------------- tulis

/// Mencatat (atau memperbarui) konfirmasi afiliasi dari klinik selama pengajuan Menunggu verifikasi (AC1). E-10.
pub(super) async fn record_affiliation(
    d: &ReviewDeps<'_>,
    principal: &Principal,
    route: &str,
    health_worker_id: Uuid,
    input: AffiliationInput,
) -> Result<RecordedAffiliation, ReviewError> {
    gate(principal, route)?;
    let ctx = context(principal, route)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    let now = d.clock.now();
    let result = in_audited_tx(d.pool, d.clock, move |conn| {
        Box::pin(async move {
            let locked = repo::lock_health_worker(conn, health_worker_id)
                .await?
                .ok_or(ReviewError::NotFound)?;
            if locked.verification_status != VerificationStatus::Pending.as_str() {
                return Err(ReviewError::AlreadyDecided);
            }
            let existing = repo::live_confirmation(conn, health_worker_id).await?;
            let row = NewConfirmation {
                id: existing.as_ref().map_or_else(new_id, |c| c.id),
                health_worker_id,
                confirmed_on: input.confirmed_on,
                confirmation_method: &input.confirmation_method,
                clinic_officer_name: &input.clinic_officer_name,
                actor: me,
                now,
            };
            let mut changes = vec![
                FieldChange::changed("confirmed_on"),
                FieldChange::changed("confirmation_method"),
                FieldChange::changed("clinic_officer_name"),
            ];
            if existing.is_some() {
                if repo::update_confirmation(conn, &row).await? != 1 {
                    return Err(ReviewError::Internal("confirmation_not_updated"));
                }
            } else {
                repo::insert_confirmation(conn, &row).await?;
                changes.insert(
                    0,
                    FieldChange::new(
                        "health_worker_id",
                        None,
                        Some(Value::Uuid(health_worker_id)),
                    ),
                );
            }
            let ev = event(
                EventCode::E10,
                AFFILIATION_ACTION,
                &tx_actor,
                &AFFILIATION_POLICY,
                row.id,
                health_worker_id,
                locked.partner_id,
                changes,
                Outcome::success(),
                &ctx,
            )?;
            Ok(((), vec![ev]))
        })
    })
    .await;
    audited(result)?;
    tracing::info!(health_worker_id = %health_worker_id, "health_worker_affiliation_recorded");
    Ok(RecordedAffiliation {
        health_worker_id,
        recorded_at: now,
    })
}

/// Menyetujui pengajuan (AC1, AC2; BR-102).
pub(super) async fn approve(
    d: &ReviewDeps<'_>,
    principal: &Principal,
    route: &str,
    health_worker_id: Uuid,
    documents_version: &str,
) -> Result<DecisionOutcome, ReviewError> {
    decide(
        d,
        principal,
        route,
        health_worker_id,
        None,
        documents_version,
    )
    .await
}

/// Menolak pengajuan dengan kode alasan (AC3).
pub(super) async fn reject(
    d: &ReviewDeps<'_>,
    principal: &Principal,
    route: &str,
    health_worker_id: Uuid,
    reason_code: &str,
    documents_version: &str,
) -> Result<DecisionOutcome, ReviewError> {
    gate(principal, route)?;
    let reason = RejectionReason::parse(reason_code).ok_or_else(invalid_reason)?;
    decide(
        d,
        principal,
        route,
        health_worker_id,
        Some(reason),
        documents_version,
    )
    .await
}

fn invalid_reason() -> ReviewError {
    ReviewError::Validation(vec![FieldError::new(
        "reason_code",
        "invalid_choice",
        "Pilih alasan penolakan dari daftar",
    )])
}

/// Jalur keputusan bersama: `reason = None` = setuju, `Some` = tolak.
async fn decide(
    d: &ReviewDeps<'_>,
    principal: &Principal,
    route: &str,
    health_worker_id: Uuid,
    reason: Option<RejectionReason>,
    documents_version: &str,
) -> Result<DecisionOutcome, ReviewError> {
    gate(principal, route)?;
    let ctx = context(principal, route)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    let now = d.clock.now();
    let seen = documents_version.to_string();
    let (to, action) = match reason {
        None => (VerificationStatus::Approved, APPROVED_ACTION),
        Some(_) => (VerificationStatus::Rejected, REJECTED_ACTION),
    };
    let tx_ctx = ctx.clone();
    let result = in_audited_tx(d.pool, d.clock, move |conn| {
        Box::pin(async move {
            let locked = repo::lock_health_worker(conn, health_worker_id)
                .await?
                .ok_or(ReviewError::NotFound)?;
            let from = corrupt(VerificationStatus::parse(&locked.verification_status))?;
            if from != VerificationStatus::Pending {
                return Err(ReviewError::AlreadyDecided);
            }
            // Dokumen dibaca di transaksi yang sama dengan kunci baris profil; keputusan terikat pengajuan yang dilihat.
            let licenses = repo::open_licenses(conn, health_worker_id).await?;
            let open: Vec<OpenLicense> = licenses.iter().map(LicenseRow::open).collect();
            if domain::documents_version(&open) != seen {
                return Err(ReviewError::ApplicationChanged);
            }
            let confirmation = repo::live_confirmation(conn, health_worker_id).await?;
            let current_confirmation = confirmation.as_ref().filter(|c| c.current).map(|c| c.id);
            if reason.is_none() {
                if current_confirmation.is_none() {
                    return Err(ReviewError::AffiliationNotRecorded);
                }
                if !domain::documents_complete(&open) {
                    return Err(ReviewError::DocumentsIncomplete);
                }
                if domain::any_expired(&open, now) {
                    return Err(ReviewError::LicenseExpired);
                }
            }
            if let Some(r) = reason {
                // AC3: daftar alasan dikelola lewat migrasi data; kode yang tidak aktif di sana ditolak.
                let active = files::active_reason_codes(conn, REJECTION_CONTEXT)
                    .await
                    .map_err(|_| ReviewError::Database)?;
                if !active.iter().any(|a| a.code == r.as_str()) {
                    return Err(invalid_reason());
                }
            }
            let decision_id = new_id();
            repo::insert_decision(
                conn,
                &NewDecision {
                    id: decision_id,
                    health_worker_id,
                    decision: to.as_str(),
                    affiliation_confirmation_id: current_confirmation,
                    reason_code: reason.map(RejectionReason::as_str),
                    actor: me,
                    now,
                },
            )
            .await?;
            if repo::set_decided_status(conn, health_worker_id, to.as_str(), me, now).await? != 1 {
                // Baris terkunci dan statusnya sudah diperiksa; selisih berarti data tidak konsisten.
                return Err(ReviewError::Internal("status_not_updated"));
            }
            if reason.is_none() {
                repo::approve_open_licenses(conn, health_worker_id, me, now).await?;
            }
            // AC1/AC3: tenaga kesehatan diberi tahu (email + di dalam aplikasi, TD-1003) di transaksi keputusan; alasan
            // dibaca di layar status verifikasinya. Gagal menulis pemberitahuan = keputusan batal (gagal-tertutup).
            let notice = match reason {
                None => PractitionerNotificationEvent::VerificationApproved,
                Some(_) => PractitionerNotificationEvent::VerificationRejected,
            };
            notify_practitioner(
                conn,
                notice,
                locked.account_id,
                decision_id,
                &FixedClock::new(now),
            )
            .await
            .map_err(|_| ReviewError::Internal("practitioner_notification"))?;
            let mut changes = vec![FieldChange::new(
                "verification_status",
                Some(code_value(from.as_str())?),
                Some(code_value(to.as_str())?),
            )];
            if let Some(r) = reason {
                changes.push(FieldChange::new(
                    "reason_code",
                    None,
                    Some(code_value(r.as_str())?),
                ));
            }
            let ev = event(
                EventCode::E10,
                action,
                &tx_actor,
                &HEALTH_WORKER_POLICY,
                health_worker_id,
                health_worker_id,
                locked.partner_id,
                changes,
                Outcome::success(),
                &tx_ctx,
            )?;
            Ok((locked.partner_id, vec![ev]))
        })
    })
    .await;
    match audited(result) {
        Ok(_) => {
            tracing::info!(health_worker_id = %health_worker_id, status = to.as_str(), "health_worker_verification_decided");
            Ok(DecisionOutcome {
                health_worker_id,
                status: to,
                reason,
                decided_at: now,
            })
        }
        Err(e) => {
            if let Some(code) = e.lost_decision_reason() {
                record_lost_decision(d, principal, &ctx, action, health_worker_id, code).await;
            }
            Err(e)
        }
    }
}

/// Keputusan yang ditolak aturan tercatat E-10 hasil gagal di transaksi tersendiri (TC-US-203-2, TC-US-203-5
/// "ditolak dan tercatat"). Klinik penaung dibaca ulang untuk tenant; profil yang tidak terbaca = tanpa event.
async fn record_lost_decision(
    d: &ReviewDeps<'_>,
    principal: &Principal,
    ctx: &AuditContext,
    action: &'static str,
    health_worker_id: Uuid,
    reason: &'static str,
) {
    let Ok(code) = Code::new(reason) else {
        return;
    };
    let partner_id = match d.pool.acquire().await {
        Ok(mut conn) => match repo::health_worker(&mut conn, health_worker_id).await {
            Ok(Some(hw)) => hw.partner_id,
            _ => return,
        },
        Err(_) => return,
    };
    let Ok(a) = actor(principal) else {
        return;
    };
    if let Ok(ev) = event(
        EventCode::E10,
        action,
        &a,
        &HEALTH_WORKER_POLICY,
        health_worker_id,
        health_worker_id,
        partner_id,
        vec![],
        Outcome::failure(code),
        ctx,
    ) {
        record_failed(d.pool, d.clock, ev).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_size_bounds() {
        assert_eq!(page_size(None).ok(), Some(DEFAULT_PAGE_SIZE));
        assert_eq!(page_size(Some(100)).ok(), Some(100));
        assert!(page_size(Some(0)).is_err());
        assert!(page_size(Some(101)).is_err());
    }

    #[test]
    fn audit_policies_and_codes_are_valid() {
        assert!(HEALTH_WORKER_POLICY.validate().is_ok());
        assert!(AFFILIATION_POLICY.validate().is_ok());
        for c in [
            OPENED_ACTION,
            AFFILIATION_ACTION,
            APPROVED_ACTION,
            REJECTED_ACTION,
            "already_decided",
            "application_changed",
            "affiliation_not_recorded",
            "license_expired",
            "documents_incomplete",
        ] {
            assert!(Code::new(c).is_ok(), "{c}");
        }
        for r in RejectionReason::ALL {
            assert!(Code::new(r.as_str()).is_ok());
        }
    }

    #[test]
    fn rule_rejections_map_to_registered_conflict_codes() {
        for (e, rc) in [
            (ReviewError::AffiliationNotRecorded, "3170"),
            (ReviewError::LicenseExpired, "3171"),
            (ReviewError::DocumentsIncomplete, "3172"),
            (ReviewError::AlreadyDecided, "3173"),
            (ReviewError::ApplicationChanged, "3174"),
        ] {
            assert_eq!(e.response_code().as_str(), rc);
            assert_eq!(e.response_code().http_status().as_u16(), 409);
            assert!(e.lost_decision_reason().is_some());
        }
        assert!(ReviewError::NotFound.lost_decision_reason().is_none());
    }
}
