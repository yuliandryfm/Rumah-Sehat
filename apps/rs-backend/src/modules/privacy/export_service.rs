//! Use case salinan data pribadi sisi pasien (US-1604; DD A17.5; T1 EP-16, ADR-011 butir 9, ADR-018 butir 3).
//!
//! - Ketersediaan ([`availability`]): permintaan milik pasien akun pemanggil (KU-03; milik pasien lain = `404` dan
//!   penolakannya dicatat E-05 hasil gagal); jenis "akses dan salinan" atau "portabilitas"; siap saat permintaan
//!   Selesai; masa unduh 7 hari sejak Selesai.
//! - URL unduh ([`download_url`]): autentikasi ulang `auth_time` ≤ 5 menit (`401` `2008` tanpa efek, US-1604 AC2 seperti
//!   US-1602 AC1). Unduhan pertama menyusun salinan dari modul pemilik datanya (lewat `api.rs` masing-masing: `profile`,
//!   `ordering`, `payment`, `notification`; TD-1420; keterangan riwayat status pesanan dan isi keluhan awal konsultasi
//!   dibuka lewat modul `ordering` dengan keyring DEK, TD-2361, TD-2360), menulis
//!   objek ke bucket `export` di luar transaksi, lalu `stored_file`, `data_export_package`, dan event E-12 di satu
//!   `audit::in_audited_tx`. Unduhan berikutnya hanya menulis E-12. Setiap unduhan menerbitkan URL baru berumur
//!   pendek (`DOWNLOAD_URL_TTL`, ADR-018 butir 3) setelah E-12 di-commit; berkas hanya dapat dibuka akun pemohon
//!   (`FileAccess::Owner`).
//!
//! Tidak pernah mencatat isi salinan (termasuk keterangan riwayat status dan keluhan awal yang sudah dibuka), URL, nomor permintaan, atau
//! ID subjek di application log.

use super::dsr_domain::{DataSubjectRequestType, RequestStatus};
use super::dsr_repo::{self, RepoError, RequestHeader};
use super::export_domain::{
    AccountContact, AddressRecord, AttendanceRecord, ConsultationDetail, DocumentInput,
    ExportFormat, IdentityRecord, NotificationRecord, OrderDetail, OrderRecord, PaymentRecord,
    PersonRecord, RefundRecord, RegistrationDetail, StatusEventRecord, UnconfirmedReceiptRecord,
    UnpaidAttemptRecord, available_until, build_document, produces_copy, still_downloadable,
};
use super::export_repo::{self as repo, NewPackage};
use crate::modules::corporate::api as corporate;
use crate::modules::notification::api as notification;
use crate::modules::ordering::api::{self as ordering, ExportedOrder, OrderingError};
use crate::modules::payment::api::{self as payment, OrderPaymentRecord};
use crate::modules::platform::api::{
    self as platform, ContainerType, DownloadRequest, FileAccess, FileContainer, FileError,
    FileStorage, GeneratedFormat, UploadPurpose,
};
use crate::modules::profile::api::{self as profile, IdentityServices, ProfileError};
use audit::{
    Actor as AuditActor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Subject, in_audited_tx,
};
use authz::{AccountType, Principal, SensitiveTarget, visible_sensitive_object};
use envelope::{ApiError, FieldError, ResponseCode, codes};
use foundation::{Clock, Uuid, new_id};
use std::collections::HashMap;
use std::fmt;
use time::OffsetDateTime;

/// Pola rute (catatan penolakan dan security log, bukan URL berisi ID).
pub(super) const ROUTE_AVAILABILITY: &str =
    "/patient/v1/data-subject-requests/{request_id}/data-export";
pub(super) const ROUTE_DOWNLOAD: &str =
    "/patient/v1/data-subject-requests/{request_id}/data-export/download-url";

/// Objek audit E-12 unduhan salinan: hanya ID paket dan format (kode), tanpa isi.
static DATA_EXPORT_PACKAGE_OBJECT: ObjectPolicy =
    ObjectPolicy::non_clinical("data_export_package", &[FieldRule::value("format")]);

/// Galat use case salinan data pribadi.
#[derive(Debug)]
pub(super) enum ExportError {
    /// Permintaan tidak ada atau milik pasien lain, atau akun tanpa data pasien (404, KU-03).
    NotFound,
    /// Autentikasi terakhir lebih tua dari 5 menit atau tidak ada (401 `2008`).
    ReauthRequired,
    /// Salinan tidak tersedia untuk permintaan ini: jenis bukan akses/portabilitas, belum Selesai, atau masa unduh
    /// 7 hari sudah lewat (409 `3005`); klien membaca keadaan lewat endpoint ketersediaan.
    NotAvailable,
    /// Isian tidak valid (422).
    Validation(Vec<FieldError>),
    /// Badan permintaan melebihi batas (413 `1005`).
    PayloadTooLarge,
    /// Badan bukan JSON (415 `1004`).
    UnsupportedMediaType,
    /// Database, object storage, atau dependensi tidak tersedia (503).
    Unavailable,
    /// Galat tak terduga (500); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("tidak ditemukan"),
            Self::ReauthRequired => f.write_str("perlu autentikasi ulang"),
            Self::NotAvailable => f.write_str("salinan tidak tersedia"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::PayloadTooLarge => f.write_str("badan terlalu besar"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::Unavailable => f.write_str("layanan tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for ExportError {}

impl ApiError for ExportError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::NotFound => codes::NOT_FOUND,
            Self::ReauthRequired => codes::REAUTHENTICATION_REQUIRED,
            Self::NotAvailable => codes::STATUS_CONFLICT,
            Self::Validation(_) => codes::INVALID,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::Unavailable => codes::UNAVAILABLE,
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

impl From<RepoError> for ExportError {
    fn from(e: RepoError) -> Self {
        match e {
            RepoError::Unavailable => Self::Unavailable,
            RepoError::Corrupt => Self::Internal("corrupt_row"),
            RepoError::Database => Self::Internal("database"),
        }
    }
}

fn profile_error(e: ProfileError) -> ExportError {
    match e {
        ProfileError::Database => ExportError::Unavailable,
        _ => ExportError::Internal("profile_lookup"),
    }
}

fn ordering_error(e: OrderingError) -> ExportError {
    match e {
        OrderingError::Database | OrderingError::Unavailable => ExportError::Unavailable,
        _ => ExportError::Internal("ordering_lookup"),
    }
}

fn file_error(e: FileError) -> ExportError {
    match e {
        FileError::StorageUnavailable | FileError::Busy => ExportError::Unavailable,
        _ => ExportError::Internal("file"),
    }
}

fn audited_error(e: AuditedTxError<ExportError>) -> ExportError {
    match e {
        AuditedTxError::Work(e) => e,
        AuditedTxError::Audit(_) => ExportError::Internal("audit"),
        AuditedTxError::Database { .. } => ExportError::Unavailable,
    }
}

fn code(v: &str) -> Result<Code, ExportError> {
    Code::new(v).map_err(|_| ExportError::Internal("audit_code"))
}

/// Ketergantungan satu pemanggilan use case.
pub(super) struct Ctx<'a> {
    pub(super) pool: &'a sqlx::PgPool,
    pub(super) clock: &'a dyn Clock,
    pub(super) storage: &'a FileStorage,
    pub(super) identity: &'a IdentityServices,
    /// Keyring DEK untuk membuka keterangan riwayat status pesanan (TD-2361) dan keluhan awal konsultasi (TD-2360);
    /// `None` = belum terpasang (salinan yang memuat keterangan atau keluhan dijawab `503`, bukan disalin tanpa isi).
    pub(super) keyring: Option<&'a dyn crypto::DataKeyring>,
}

/// Keadaan salinan satu permintaan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExportState {
    /// Jenis permintaan tidak menghasilkan salinan.
    NotApplicable,
    /// Permintaan belum Selesai (atau Ditolak).
    NotReady,
    /// Dapat diunduh sampai `available_until`.
    Available,
    /// Masa unduh sudah lewat.
    Expired,
}

/// Ketersediaan salinan.
#[derive(Debug, Clone)]
pub(super) struct ExportAvailability {
    pub(super) state: ExportState,
    pub(super) available_until: Option<OffsetDateTime>,
}

/// URL unduh satu berkas salinan. URL adalah rahasia: `Debug` tanpa URL, tidak pernah dicatat.
pub(super) struct DownloadView {
    pub(super) url: String,
    pub(super) url_expires_at: OffsetDateTime,
    pub(super) available_until: OffsetDateTime,
    pub(super) mime_type: String,
    pub(super) size_bytes: i32,
}

impl fmt::Debug for DownloadView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DownloadView")
            .field("url", &"[REDACTED]")
            .field("url_expires_at", &self.url_expires_at)
            .finish_non_exhaustive()
    }
}

/// Akun pasien beserta ID pasiennya; akun tanpa data pasien = `404`.
async fn require_patient(ctx: &Ctx<'_>, p: &Principal) -> Result<Uuid, ExportError> {
    if p.account_type() != AccountType::Patient {
        return Err(ExportError::NotFound);
    }
    profile::patient_id_of_account(ctx.pool, p.account_id())
        .await
        .map_err(profile_error)?
        .ok_or(ExportError::NotFound)
}

/// Permintaan milik pasien; milik pasien lain dicatat E-05 hasil gagal (KU-03) dan dijawab `404` yang sama.
async fn owned(
    ctx: &Ctx<'_>,
    principal: &Principal,
    route: &str,
    patient_id: Uuid,
    request_id: Uuid,
) -> Result<RequestHeader, ExportError> {
    if let Some(h) = dsr_repo::owned_request(ctx.pool, request_id, patient_id).await? {
        return Ok(h);
    }
    let found = dsr_repo::request_owner(ctx.pool, request_id).await?;
    let _ = visible_sensitive_object(
        principal,
        route,
        found,
        |_| false,
        |o| SensitiveTarget {
            object_type: "data_subject_request",
            object_id: request_id,
            subject_care_recipient_id: o.care_recipient_id,
        },
    );
    Err(ExportError::NotFound)
}

/// Keadaan salinan permintaan dan waktu Selesai-nya (bila ada).
async fn state_of(
    ctx: &Ctx<'_>,
    h: &RequestHeader,
    now: OffsetDateTime,
) -> Result<(ExportState, Option<OffsetDateTime>), ExportError> {
    let t = DataSubjectRequestType::parse(&h.request_type)
        .ok_or(ExportError::Internal("corrupt_row"))?;
    if !produces_copy(t) {
        return Ok((ExportState::NotApplicable, None));
    }
    let status = RequestStatus::parse(&h.status).ok_or(ExportError::Internal("corrupt_row"))?;
    if status != RequestStatus::Completed {
        return Ok((ExportState::NotReady, None));
    }
    let ready = repo::completed_at(ctx.pool, h.id)
        .await?
        .ok_or(ExportError::Internal("completed_without_event"))?;
    let state = if still_downloadable(ready, now) {
        ExportState::Available
    } else {
        ExportState::Expired
    };
    Ok((state, Some(ready)))
}

/// US-1604 AC2: keadaan salinan permintaan milik pemanggil (untuk tampilan aplikasi). Tanpa autentikasi ulang dan
/// tanpa audit: tidak membuka isi data.
pub(super) async fn availability(
    ctx: &Ctx<'_>,
    principal: &Principal,
    request_id: Uuid,
) -> Result<ExportAvailability, ExportError> {
    let patient_id = require_patient(ctx, principal).await?;
    let h = owned(ctx, principal, ROUTE_AVAILABILITY, patient_id, request_id).await?;
    let (state, ready) = state_of(ctx, &h, ctx.clock.now()).await?;
    Ok(ExportAvailability {
        state,
        available_until: ready.map(available_until),
    })
}

fn person(r: &profile::CareRecipientRecord) -> PersonRecord<'_> {
    PersonRecord {
        care_recipient_id: r.id,
        is_account_owner: r.is_account_owner,
        relationship: r.relationship.as_deref(),
        full_name: &r.full_name,
        birth_date: r.birth_date,
        sex: &r.sex,
        recorded_at: r.created_at,
    }
}

fn refund_record(r: &payment::PatientRefundSummary) -> RefundRecord {
    RefundRecord {
        status: r.status.as_str(),
        amount_idr: r.amount_idr,
        created_at: r.created_at,
        updated_at: r.updated_at,
    }
}

fn order_record<'a>(
    o: &'a ExportedOrder,
    payments: &'a HashMap<Uuid, OrderPaymentRecord>,
) -> OrderRecord<'a> {
    let paid = payments.get(&o.order_id);
    let detail = if o.is_consultation() {
        OrderDetail::Consultation(o.consultation.as_ref().map(|c| {
            ConsultationDetail {
                consultation_mode: &c.consultation_mode,
                scheduled_start_at: c.scheduled_start_at,
                scheduled_end_at: c.scheduled_end_at,
                duration_minutes: c.duration_minutes,
                health_worker_name: c.health_worker_name.as_deref(),
                health_worker_profession: c.health_worker_profession,
                has_chief_complaint: c.has_chief_complaint,
                chief_complaint: c.chief_complaint.as_ref().map(|t| t.expose().as_str()),
                patient_attendance: c
                    .patient_attendance
                    .iter()
                    .map(|a| AttendanceRecord {
                        event_type: &a.event_type,
                        occurred_at: a.occurred_at,
                    })
                    .collect(),
            }
        }))
    } else {
        OrderDetail::Registration(o.registration.as_ref().map(|r| RegistrationDetail {
            service_name: &r.service_name,
            scheduled_start_at: r.scheduled_start_at,
            scheduled_end_at: r.scheduled_end_at,
            time_zone: &r.time_zone,
        }))
    };
    OrderRecord {
        order_id: o.order_id,
        order_number: &o.order_number,
        order_kind: &o.order_kind,
        care_recipient_id: o.care_recipient_id,
        partner_name: o.partner_name.as_deref(),
        status: &o.status,
        status_updated_at: o.status_updated_at,
        created_at: o.created_at,
        quoted_price_idr: o.quoted_price_idr,
        detail,
        payment: paid
            .and_then(|p| p.captured.as_ref())
            .map(|c| PaymentRecord {
                paid_at: c.paid_at,
                amount_idr: c.amount_idr,
                method_code: &c.method_code,
                method_name: &c.method_name,
            }),
        refunds: paid
            .map(|p| p.refunds.iter().map(refund_record).collect())
            .unwrap_or_default(),
        unconfirmed_payment_receipts: paid
            .map(|p| {
                p.unconfirmed_receipts
                    .iter()
                    .map(|r| UnconfirmedReceiptRecord {
                        received_at: r.received_at,
                        amount_idr: r.amount_idr,
                        outcome: r.outcome,
                        method_code: &r.method_code,
                        method_name: &r.method_name,
                        refund: r.refund.as_ref().map(refund_record),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        unpaid_payment_attempts: paid
            .map(|p| {
                p.unpaid_attempts
                    .iter()
                    .map(|a| UnpaidAttemptRecord {
                        created_at: a.created_at,
                        method_code: &a.method_code,
                        method_name: &a.method_name,
                        amount_idr: a.amount_idr,
                        expires_at: a.expires_at,
                        status: a.status,
                        status_updated_at: a.status_updated_at,
                    })
                    .collect()
            })
            .unwrap_or_default(),
        status_history: o
            .status_history
            .iter()
            .map(|e| StatusEventRecord {
                version: e.version,
                from_status: e.from_status.as_deref(),
                to_status: &e.to_status,
                reason_code: e.reason_code.as_deref(),
                actor_type: &e.actor_type,
                created_at: e.created_at,
                has_note: e.has_note,
                note: e.note.as_ref().map(|n| n.expose().as_str()),
            })
            .collect(),
    }
}

/// Menyusun dokumen salinan dari modul pemilik data: profil, identitas, anggota keluarga (`profile`); pesanan
/// (`ordering`) beserta pembayaran dan refund (`payment`); kotak notifikasi (`notification`). Cakupan per subjek:
/// pemilik akun = semua pesanan pasien dan kotak notifikasi akun; anggota keluarga = pesanan untuk anggota itu saja,
/// tanpa notifikasi (TC-US-1604-2, KEPUTUSAN-3442).
async fn assemble(
    ctx: &Ctx<'_>,
    principal: &Principal,
    patient_id: Uuid,
    h: &RequestHeader,
    completed_at: OffsetDateTime,
    now: OffsetDateTime,
) -> Result<Vec<u8>, ExportError> {
    let request_type = DataSubjectRequestType::parse(&h.request_type)
        .ok_or(ExportError::Internal("corrupt_row"))?;
    let people = profile::care_recipients_for_data_export(ctx.pool, patient_id)
        .await
        .map_err(profile_error)?;
    let subject = people
        .iter()
        .find(|p| p.id == h.care_recipient_id)
        // Subjek terhapus sejak permintaan diajukan: tidak ada data diri yang dapat disalin.
        .ok_or(ExportError::NotAvailable)?;
    let identity = profile::identity_status(ctx.identity, principal, ROUTE_DOWNLOAD, subject.id)
        .await
        .map_err(profile_error)?;
    let (owner_profile, addresses) = if subject.is_account_owner {
        let p = profile::get_profile(ctx.identity, principal)
            .await
            .map_err(profile_error)?;
        let a = profile::list_addresses(ctx.identity, principal)
            .await
            .map_err(profile_error)?;
        (Some(p), a)
    } else {
        (None, Vec::new())
    };
    // Pesanan hanya milik pasien pemohon (`patient_order.patient_id`); salinan anggota keluarga hanya pesanan anggota itu.
    let order_scope = (!subject.is_account_owner).then_some(subject.id);
    let orders = ordering::orders_for_data_export(ctx.pool, ctx.keyring, patient_id, order_scope)
        .await
        .map_err(ordering_error)?;
    // Pembayaran per halaman pesanan yang sama (TD-2365): larik ID per query terbatas; hasil per pesanan digabung.
    let order_ids: Vec<Uuid> = orders.iter().map(|o| o.order_id).collect();
    let mut payments = HashMap::new();
    for page in order_ids.chunks(ordering::EXPORT_ORDER_BATCH) {
        payments.extend(
            payment::patient_order_payments_for_data_export(ctx.pool, page)
                .await
                .map_err(|_| ExportError::Unavailable)?,
        );
    }
    // Kotak notifikasi milik akun (pemilik akun), bukan milik anggota keluarga.
    let notifications = if subject.is_account_owner {
        notification::inbox_for_data_export(ctx.pool, principal.account_id())
            .await
            .map_err(|_| ExportError::Unavailable)?
    } else {
        Vec::new()
    };
    let input = DocumentInput {
        generated_at: now,
        request_number: &h.request_number,
        request_type,
        submitted_at: h.created_at,
        completed_at,
        subject: person(subject),
        contact: owner_profile.as_ref().map(|p| AccountContact {
            phone: p.phone.as_deref(),
            email: p.email.as_deref(),
        }),
        addresses: addresses
            .iter()
            .map(|a| AddressRecord {
                label: a.label.as_deref(),
                recipient_name: &a.recipient_name,
                recipient_phone: &a.recipient_phone,
                address_line: &a.address_line,
                province_name: &a.province_name,
                city_name: &a.city_name,
                postal_code: a.postal_code.as_deref(),
                notes: a.notes.as_deref(),
                time_zone: &a.time_zone,
                is_default: a.is_default,
            })
            .collect(),
        identity: IdentityRecord {
            status: identity.status,
            nik_last4: identity.nik_last4.as_deref(),
            submitted_at: identity.submitted_at,
        },
        // Anggota keluarga hanya pada salinan pemilik akun (TC-US-1604-2: hanya data subjek itu).
        family_members: if subject.is_account_owner {
            people
                .iter()
                .filter(|p| !p.is_account_owner)
                .map(person)
                .collect()
        } else {
            Vec::new()
        },
        orders: orders.iter().map(|o| order_record(o, &payments)).collect(),
        notifications: notifications
            .iter()
            .map(|n| NotificationRecord {
                created_at: n.created_at,
                event_type: &n.event_type,
                template_code: &n.template_code,
                target_type: n.target_type.as_deref(),
                target_id: n.target_id,
                order_kind: n.order_kind.as_deref(),
                read_at: n.read_at,
            })
            .collect(),
    };
    build_document(&input).map_err(|_| ExportError::Internal("document"))
}

/// Event E-12 unduhan salinan (PRD §7.1 "unduh salinan data pribadi"), subjek = penerima layanan subjek permintaan.
fn download_event(
    principal: &Principal,
    package_id: Uuid,
    subject: Uuid,
    format: ExportFormat,
    audit_ctx: &AuditContext,
) -> Result<AuditEvent, ExportError> {
    Ok(AuditEvent::new(
        EventCode::E12,
        code("personal_data_copy_downloaded")?,
        AuditActor::account(principal.account_id(), code("patient")?, Vec::new()),
        ObjectRef::with_uuid(&DATA_EXPORT_PACKAGE_OBJECT, package_id),
    )
    .subject(Subject::care_recipient(subject))
    .change(audit::FieldChange::new(
        "format",
        None,
        Some(
            audit::Value::code(format.as_str())
                .map_err(|_| ExportError::Internal("audit_value"))?,
        ),
    ))
    .outcome(Outcome::success())
    .context(audit_ctx))
}

/// US-1604 AC1, AC2: URL unduh berkas salinan permintaan milik pemanggil setelah autentikasi ulang. Unduhan pertama
/// membuat berkasnya.
pub(super) async fn download_url(
    ctx: &Ctx<'_>,
    principal: &Principal,
    request_id: Uuid,
    format: ExportFormat,
) -> Result<DownloadView, ExportError> {
    let now = ctx.clock.now();
    let patient_id = require_patient(ctx, principal).await?;
    // Autentikasi ulang sebelum apa pun yang menyentuh data subjek (aplikasi memicu login ulang max_age=0).
    corporate::require_recent_authentication(principal, now)
        .map_err(|_| ExportError::ReauthRequired)?;
    let h = owned(ctx, principal, ROUTE_DOWNLOAD, patient_id, request_id).await?;
    let (state, ready) = state_of(ctx, &h, now).await?;
    let (ExportState::Available, Some(ready)) = (state, ready) else {
        return Err(ExportError::NotAvailable);
    };
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!(route = ROUTE_DOWNLOAD, "client_ip_missing");
        ExportError::Internal("client_ip_missing")
    })?;
    let audit_ctx = AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::PatientApp).ip(ip),
    );
    let subject = h.care_recipient_id;
    let file_id = match repo::package(ctx.pool, request_id, format.as_str()).await? {
        Some(existing) => {
            let event = download_event(principal, existing.id, subject, format, &audit_ctx)?;
            record_download(ctx, event).await?;
            existing.file_id
        }
        None => {
            create_and_record(
                ctx, principal, patient_id, &h, ready, format, &audit_ctx, now,
            )
            .await?
        }
    };
    let ticket = platform::issue_download_url(
        ctx.pool,
        ctx.clock,
        ctx.storage,
        principal,
        &audit_ctx,
        DownloadRequest {
            stored_file_id: file_id,
            purpose: UploadPurpose::DataExport,
            route: ROUTE_DOWNLOAD,
            access: FileAccess::Owner,
        },
    )
    .await
    .map_err(|e| match e {
        // Berkas paket milik pemohon selalu ada; selain itu kesalahan data.
        FileError::NotFound => ExportError::Internal("export_file_missing"),
        e => file_error(e),
    })?;
    Ok(DownloadView {
        url: ticket.url,
        url_expires_at: ticket.expires_at,
        available_until: available_until(ready),
        mime_type: ticket.mime_type,
        size_bytes: ticket.size_bytes,
    })
}

async fn record_download(ctx: &Ctx<'_>, event: AuditEvent) -> Result<(), ExportError> {
    in_audited_tx(ctx.pool, ctx.clock, move |_conn| {
        Box::pin(async move { Ok::<_, ExportError>(((), vec![event])) })
    })
    .await
    .map_err(audited_error)
}

/// Unduhan pertama: susun, tulis objek (di luar transaksi), lalu `stored_file` + paket + E-12 di satu transaksi.
/// Pembuatan bersamaan untuk permintaan dan format yang sama: yang kalah membatalkan transaksinya (objeknya menjadi
/// yatim dan dibersihkan rekonsiliasi bucket) lalu memakai paket yang menang.
#[allow(clippy::too_many_arguments)]
async fn create_and_record(
    ctx: &Ctx<'_>,
    principal: &Principal,
    patient_id: Uuid,
    h: &RequestHeader,
    ready: OffsetDateTime,
    format: ExportFormat,
    audit_ctx: &AuditContext,
    now: OffsetDateTime,
) -> Result<Uuid, ExportError> {
    let bytes = assemble(ctx, principal, patient_id, h, ready, now).await?;
    let generated = platform::upload_generated_file(
        ctx.clock,
        ctx.storage,
        UploadPurpose::DataExport,
        GeneratedFormat::Json,
        bytes,
    )
    .await
    .map_err(file_error)?;
    let package_id = new_id();
    let request_id = h.id;
    let account_id = principal.account_id();
    let event = download_event(
        principal,
        package_id,
        h.care_recipient_id,
        format,
        audit_ctx,
    )?;
    let created = in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            let file_id = platform::record_generated_file(
                &mut *conn,
                &generated,
                account_id,
                account_id,
                Some(FileContainer {
                    container_type: ContainerType::DataSubjectRequest,
                    container_id: request_id,
                }),
            )
            .await
            .map_err(file_error)?;
            let inserted = repo::insert_package(
                &mut *conn,
                &NewPackage {
                    id: package_id,
                    created_at: now,
                    created_by: account_id,
                    request_id,
                    format: format.as_str(),
                    file_id,
                    download_expires_at: available_until(ready),
                },
            )
            .await?;
            if !inserted {
                return Err(ExportError::Internal("package_race"));
            }
            Ok((file_id, vec![event]))
        })
    })
    .await
    .map_err(audited_error);
    match created {
        Ok(file_id) => Ok(file_id),
        Err(ExportError::Internal("package_race")) => {
            let existing = repo::package(ctx.pool, request_id, format.as_str())
                .await?
                .ok_or(ExportError::Internal("package_race"))?;
            let event = download_event(
                principal,
                existing.id,
                h.care_recipient_id,
                format,
                audit_ctx,
            )?;
            record_download(ctx, event).await?;
            Ok(existing.file_id)
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: docs/05-response-codes.md (kode umum), US-1604 AC2 (2008 autentikasi ulang)
    #[test]
    fn errors_map_to_their_response_codes() {
        for (e, code) in [
            (ExportError::NotFound, "3001"),
            (ExportError::ReauthRequired, "2008"),
            (ExportError::NotAvailable, "3005"),
            (ExportError::PayloadTooLarge, "1005"),
            (ExportError::UnsupportedMediaType, "1004"),
            (ExportError::Validation(vec![]), "1001"),
            (ExportError::Unavailable, "9003"),
            (ExportError::Internal("x"), "9001"),
        ] {
            assert_eq!(e.response_code().as_str(), code, "{e}");
        }
    }
}
