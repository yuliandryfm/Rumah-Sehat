//! Use case permintaan hak subjek data sisi Petugas PDP (US-1603; DD A17.1-A17.4; T1 EP-16). Sub-peran Petugas PDP
//! ditegakkan kebijakan endpoint (`policy::privacy_officer`) sebelum fungsi di sini dipanggil.
//!
//! - Antrean ([`queue`]) dan angka antrean ([`queue_counts`]): permintaan yang masih berjalan diurutkan dari batas
//!   waktu terdekat dengan sisa waktu dan tanda mendesak (sisa 12 jam atau kurang) atau lewat batas, menurut `Clock`
//!   server (US-1603 AC1, AC2). Tanpa keterangan pemohon, jadi tanpa event akses.
//! - Detail ([`staff_request`]): membuka keterangan pemohon dan tanggapan yang didekripsi. Pembukaan dicatat E-05
//!   berhasil yang sudah di-commit sebelum dekripsi (pola KEPUTUSAN-580): gagal mencatat = tanpa data.
//! - Mulai proses ([`start`]): `received → in_progress`, E-13 di transaksi yang sama (ADR-009 butir 2).
//! - Keputusan ([`decide`]): `in_progress → completed | rejected` dengan tanggapan tertulis wajib (A17.4, dienkripsi
//!   DEK wadah permintaan; panggilan Transit sebelum transaksi, KEPUTUSAN-125) dan kode alasan untuk penolakan
//!   (DD A17.2). Riwayat status, proyeksi, tanggapan, dan E-13 ditulis di satu `in_audited_tx`. Penghapusan belum dapat
//!   dinyatakan Selesai (US-1605 AC3, L-06/PT-24). Pasien melihat tanggapan di detail permintaan (US-1603 AC3) dan
//!   diberi tahu lewat email dan di dalam aplikasi (matriks EP-10, `notification::api::notify_patient`) di transaksi
//!   yang sama; tanpa push (CR-007).
//!
//! - Pembatasan pemrosesan (US-1603 AC6): keputusan Selesai atas permintaan penundaan/pembatasan atau keberatan
//!   menerapkan "Pemrosesan dibatasi" pada akun pasien di transaksi keputusan (E-13 `processing_restricted`); hanya
//!   bila subjeknya pemilik akun (status ada di akun, belum per anggota keluarga). Petugas PDP mencabutnya lewat
//!   [`lift_restriction`] atas permintaan pasien atau setelah keberatan diputuskan (E-13
//!   `processing_restriction_lifted`); akun kembali ke status menurut bukti persetujuan terakhir. Keduanya di bawah kunci
//!   persetujuan pasien yang sama dengan penarikan dan persetujuan ulang, sehingga berjalan berurutan.
//!
//! - Bukti pengerjaan (US-1603 AC7): keputusan dapat melampirkan satu berkas bukti (modul [`super::dsr_evidence`]);
//!   `stored_file` dan `evidence_file_id` ditulis di transaksi keputusan, E-13 keputusan memuat `evidence_file_id`.
//!
//! Tidak pernah mencatat isi keterangan, isi tanggapan, nomor permintaan, atau ID subjek di application log.

use super::dsr_domain::{
    Actor, DataSubjectRequestType, Decision, RequestRules, RequestStatus, RestrictionLiftReason,
    URGENT_WINDOW, Urgency, applies_restriction, completion_blocked, normalize_response, urgency,
};
use super::dsr_evidence as evidence;
use super::dsr_repo::{EventDetails, RepoError, RequestStatusStore};
use super::dsr_service::{
    Ctx, DATA_SUBJECT_REQUEST_OBJECT, ResponseView, audit_code, audited_error, crypto_error,
    open_detail, open_key, open_response, page_size, profile_error, repo_error,
};
use super::dsr_staff_repo::{self as repo, NewResponse, QueueFilter, StaffRow};
use super::error::RequestError;
use super::grant_repo;
use super::withdraw_repo;
use super::withdraw_service::WITHDRAWABLE_TYPE;
use crate::modules::notification::api::{NotificationEvent, notify_patient};
use crate::modules::platform::api::{FileStorage, ValidatedUpload};
use crate::modules::profile::api::{
    self as profile, ProcessingStatus, ProcessingStatusChange, ProcessingStatusError,
};
use audit::{
    Actor as AuditActor, AuditContext, AuditEvent, AuditedTxError, EventCode, FieldChange,
    FieldRule, ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Subject, Value,
    in_audited_tx,
};
use authz::Principal;
use crypto::EncryptionContext;
use envelope::{FieldError, Meta};
use foundation::{FixedClock, Uuid, new_id};
use sqlx::PgConnection;
use status_flow::TransitionError;
use std::convert::Infallible;
use std::fmt;
use std::net::IpAddr;
use std::sync::Arc;
use time::OffsetDateTime;

const OPENED_ACTION: &str = "data_subject_request_opened";
const STARTED_ACTION: &str = "data_subject_request_processing_started";
const COMPLETED_ACTION: &str = "data_subject_request_completed";
const REJECTED_ACTION: &str = "data_subject_request_rejected";
const RESTRICTED_ACTION: &str = "processing_restricted";
const RESTRICTION_LIFTED_ACTION: &str = "processing_restriction_lifted";

/// Objek E-13 pembatasan pemrosesan pasien oleh Petugas PDP (DD A2.1): kode status, permintaan dasarnya, dan kode
/// alasan pencabutan; tanpa isi tanggapan atau data pasien.
pub(super) static PATIENT_RESTRICTION_OBJECT: ObjectPolicy = ObjectPolicy::non_clinical(
    "patient",
    &[
        FieldRule::value("processing_status"),
        FieldRule::value("data_subject_request_id"),
        FieldRule::value("lift_reason"),
    ],
);

/// Kelompok status antrean (parameter `status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum QueueStatus {
    /// Diterima dan Diproses (bawaan).
    Open,
    /// Satu status saja.
    Only(RequestStatus),
}

impl QueueStatus {
    fn statuses(self) -> Vec<String> {
        match self {
            Self::Open => vec![
                RequestStatus::Received.as_str().to_owned(),
                RequestStatus::InProgress.as_str().to_owned(),
            ],
            Self::Only(s) => vec![s.as_str().to_owned()],
        }
    }

    fn is_open(self) -> bool {
        match self {
            Self::Open => true,
            Self::Only(s) => s.is_open(),
        }
    }
}

/// Saringan tanda batas waktu (parameter `urgency`, hanya untuk permintaan yang masih berjalan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UrgencyFilter {
    /// Sisa lebih dari 12 jam.
    OnTrack,
    /// Sisa 12 jam atau kurang, belum lewat (US-1603 AC2).
    Urgent,
    /// Batas waktu sudah lewat.
    Overdue,
}

/// Masukan antrean.
#[derive(Debug, Clone)]
pub(super) struct QueueInput {
    pub(super) status: QueueStatus,
    pub(super) urgency: Option<UrgencyFilter>,
    pub(super) request_type: Option<DataSubjectRequestType>,
    /// Nomor `DS-YYMMDD-XXXXXX` persis (huruf besar setelah dinormalkan handler).
    pub(super) request_number: Option<String>,
    pub(super) cursor: Option<Uuid>,
    pub(super) limit: Option<i64>,
}

/// Satu baris antrean (tanpa keterangan pemohon).
#[derive(Debug, Clone)]
pub(super) struct StaffSummary {
    pub(super) id: Uuid,
    pub(super) request_number: String,
    pub(super) request_type: DataSubjectRequestType,
    pub(super) patient_id: Uuid,
    pub(super) care_recipient_id: Uuid,
    pub(super) status: RequestStatus,
    pub(super) created_at: OffsetDateTime,
    pub(super) due_at: OffsetDateTime,
    pub(super) status_since: OffsetDateTime,
    pub(super) urgency: Urgency,
    /// Detik menuju batas waktu menurut jam server (negatif = sudah lewat); `None` untuk Selesai dan Ditolak.
    pub(super) seconds_remaining: Option<i64>,
}

fn staff_summary(r: &StaffRow, now: OffsetDateTime) -> Result<StaffSummary, RequestError> {
    let status = RequestStatus::parse(&r.status).ok_or(RequestError::Internal("corrupt_row"))?;
    let u = urgency(status, r.due_at, now);
    Ok(StaffSummary {
        id: r.id,
        request_number: r.request_number.clone(),
        request_type: DataSubjectRequestType::parse(&r.request_type)
            .ok_or(RequestError::Internal("corrupt_row"))?,
        patient_id: r.patient_id,
        care_recipient_id: r.care_recipient_id,
        status,
        created_at: r.created_at,
        due_at: r.due_at,
        status_since: r.status_since,
        urgency: u,
        seconds_remaining: (u != Urgency::Closed).then(|| (r.due_at - now).whole_seconds()),
    })
}

/// US-1603 AC1, AC2: antrean Petugas PDP. Yang masih berjalan: batas waktu terdekat dulu; Selesai/Ditolak: yang
/// terakhir diputuskan dulu. Saringan batas waktu untuk Selesai/Ditolak ditolak `422`.
pub(super) async fn queue(
    ctx: &Ctx<'_>,
    input: QueueInput,
) -> Result<(Vec<StaffSummary>, Meta), RequestError> {
    let now = ctx.clock.now();
    let limit = page_size(input.limit)?;
    if input.urgency.is_some() && !input.status.is_open() {
        return Err(RequestError::Validation(vec![FieldError::new(
            "urgency",
            "not_applicable",
            "Tanda batas waktu hanya untuk permintaan yang belum selesai",
        )]));
    }
    let (due_after, due_until) = match input.urgency {
        None => (None, None),
        Some(UrgencyFilter::OnTrack) => (Some(now + URGENT_WINDOW), None),
        Some(UrgencyFilter::Urgent) => (Some(now), Some(now + URGENT_WINDOW)),
        Some(UrgencyFilter::Overdue) => (None, Some(now)),
    };
    let statuses = input.status.statuses();
    let filter = QueueFilter {
        statuses: &statuses,
        request_type: input.request_type.map(DataSubjectRequestType::as_str),
        request_number: input.request_number.as_deref(),
        due_after,
        due_until,
        after: input.cursor,
        limit: limit.saturating_add(1),
    };
    let mut rows = if input.status.is_open() {
        repo::open_queue(ctx.pool, &filter).await?
    } else {
        repo::closed_queue(ctx.pool, &filter).await?
    };
    let keep = usize::try_from(limit).map_err(|_| RequestError::Internal("limit"))?;
    let has_more = rows.len() > keep;
    rows.truncate(keep);
    let next_cursor = if has_more {
        rows.last().map(|r| r.id.hyphenated().to_string())
    } else {
        None
    };
    let items = rows
        .iter()
        .map(|r| staff_summary(r, now))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// Angka antrean yang masih berjalan (US-1603 AC1, AC2).
#[derive(Debug, Clone, Copy)]
pub(super) struct QueueCountsView {
    pub(super) received: i64,
    pub(super) in_progress: i64,
    pub(super) urgent: i64,
    pub(super) overdue: i64,
    pub(super) as_of: OffsetDateTime,
}

pub(super) async fn queue_counts(ctx: &Ctx<'_>) -> Result<QueueCountsView, RequestError> {
    let now = ctx.clock.now();
    let c = repo::queue_counts(ctx.pool, now, now + URGENT_WINDOW).await?;
    Ok(QueueCountsView {
        received: c.received,
        in_progress: c.in_progress,
        urgent: c.urgent,
        overdue: c.overdue,
        as_of: now,
    })
}

/// Satu tahap riwayat untuk staf.
#[derive(Debug, Clone)]
pub(super) struct StaffStage {
    pub(super) status: RequestStatus,
    pub(super) reason_code: Option<String>,
    pub(super) actor_type: String,
    pub(super) at: OffsetDateTime,
}

/// Detail permintaan untuk Petugas PDP. `Debug` manual: keterangan dan tanggapan (PII) tidak pernah tercetak.
#[derive(Clone)]
pub(super) struct StaffView {
    pub(super) summary: StaffSummary,
    /// Waktu autentikasi ulang pemohon dengan password saat mengajukan (verifikasi identitas pemohon, US-1602 AC1).
    pub(super) reauthenticated_at: OffsetDateTime,
    /// Subjek adalah pemilik akun (`true`) atau anggota keluarganya (`false`); `None` bila data penerima layanan
    /// sudah terhapus.
    pub(super) subject_is_account_owner: Option<bool>,
    pub(super) detail: Option<String>,
    pub(super) stages: Vec<StaffStage>,
    pub(super) response: Option<ResponseView>,
    /// Tanggapan melampirkan berkas bukti pengerjaan (US-1603 AC7); dibuka lewat URL unduh tersendiri.
    pub(super) evidence_attached: bool,
    /// Status pemrosesan akun pasien pemohon saat ini (US-1603 AC6); `None` bila pasien sudah terhapus.
    pub(super) processing_status: Option<ProcessingStatus>,
}

impl fmt::Debug for StaffView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StaffView")
            .field("summary", &self.summary)
            .field("stages", &self.stages)
            .field("response", &self.response)
            .field("evidence_attached", &self.evidence_attached)
            .field("processing_status", &self.processing_status)
            .finish_non_exhaustive()
    }
}

pub(super) fn client_ip(p: &Principal) -> Result<IpAddr, RequestError> {
    p.client_ip().ok_or_else(|| {
        tracing::error!("data_subject_request_client_ip_missing");
        RequestError::Internal("client_ip_missing")
    })
}

pub(super) fn staff_actor(p: &Principal) -> Result<AuditActor, RequestError> {
    let roles = p
        .sub_roles()
        .iter()
        .map(|r| audit_code(r.as_str()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(AuditActor::account(
        p.account_id(),
        audit_code(p.account_type().as_str())?,
        roles,
    ))
}

pub(super) fn staff_context(p: &Principal, ip: IpAddr) -> AuditContext {
    AuditContext::new(
        p.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    )
}

pub(super) fn code_value(v: &str) -> Result<Value, RequestError> {
    Value::code(v).map_err(|_| RequestError::Internal("audit_value"))
}

/// US-1603: detail permintaan untuk Petugas PDP. E-05 pembukaan di-commit sebelum keterangan dan tanggapan
/// didekripsi.
pub(super) async fn staff_request(
    ctx: &Ctx<'_>,
    principal: &Principal,
    request_id: Uuid,
) -> Result<StaffView, RequestError> {
    let now = ctx.clock.now();
    let Some(row) = repo::staff_request(ctx.pool, request_id).await? else {
        return Err(RequestError::NotFound);
    };
    let summary = staff_summary(&row, now)?;
    let ip = client_ip(principal)?;
    let event = AuditEvent::new(
        EventCode::E05,
        audit_code(OPENED_ACTION)?,
        staff_actor(principal)?,
        ObjectRef::with_uuid(&DATA_SUBJECT_REQUEST_OBJECT, request_id),
    )
    .subject(Subject::care_recipient(row.care_recipient_id))
    .outcome(Outcome::success())
    .context(&staff_context(principal, ip));
    in_audited_tx(ctx.pool, ctx.clock, move |_conn| {
        Box::pin(async move { Ok::<_, Infallible>(((), vec![event])) })
    })
    .await
    .map_err(|e| match e {
        AuditedTxError::Work(never) => match never {},
        AuditedTxError::Audit(_) => RequestError::Internal("audit"),
        AuditedTxError::Database { .. } => RequestError::Unavailable,
    })?;

    let owner = profile::care_recipient_owner(ctx.pool, row.care_recipient_id)
        .await
        .map_err(profile_error)?;
    let stages = super::dsr_repo::status_events(ctx.pool, request_id)
        .await?
        .into_iter()
        .map(|e| {
            Ok(StaffStage {
                status: RequestStatus::parse(&e.to_status)
                    .ok_or(RequestError::Internal("corrupt_row"))?,
                reason_code: e.reason_code,
                actor_type: e.actor_type,
                at: e.created_at,
            })
        })
        .collect::<Result<Vec<_>, RequestError>>()?;
    let processing_status = {
        let mut conn = ctx
            .pool
            .acquire()
            .await
            .map_err(|_| RequestError::Unavailable)?;
        profile::processing_status(&mut conn, row.patient_id)
            .await
            .map_err(processing_error)?
    };
    let detail = open_detail(ctx, request_id).await?;
    let response = open_response(ctx, request_id).await?;
    let evidence_attached = repo::evidence_file(ctx.pool, request_id).await?.is_some();
    Ok(StaffView {
        summary,
        reauthenticated_at: row.reauthenticated_at,
        subject_is_account_owner: owner.map(|o| o.is_account_owner()),
        detail,
        stages,
        response,
        evidence_attached,
        processing_status,
    })
}

/// Status setelah tindakan Petugas PDP.
#[derive(Debug, Clone, Copy)]
pub(super) struct StatusChanged {
    pub(super) id: Uuid,
    pub(super) status: RequestStatus,
    pub(super) changed_at: OffsetDateTime,
}

fn staff_transition_error(e: TransitionError<RequestStatus, RepoError>) -> RequestError {
    match e {
        TransitionError::NotAllowed { .. } | TransitionError::Contended => {
            RequestError::StatusConflict
        }
        TransitionError::Store(e) => repo_error(e),
        TransitionError::ProjectionMismatch | TransitionError::VersionOverflow => {
            RequestError::Internal("status_transition")
        }
    }
}

/// US-1603 AC3 (tahap penanganan): Petugas PDP mulai memproses permintaan yang Diterima.
pub(super) async fn start(
    ctx: &Ctx<'_>,
    principal: &Principal,
    request_id: Uuid,
) -> Result<StatusChanged, RequestError> {
    let now = ctx.clock.now();
    let Some(row) = repo::staff_request(ctx.pool, request_id).await? else {
        return Err(RequestError::NotFound);
    };
    let ip = client_ip(principal)?;
    let actor = staff_actor(principal)?;
    let audit_ctx = staff_context(principal, ip);
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    let care_recipient_id = row.care_recipient_id;
    in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            let mut store = RequestStatusStore {
                conn: &mut *conn,
                request_id,
                details: EventDetails {
                    event_id: new_id(),
                    actor: Actor::PrivacyOfficer,
                    actor_account_id: account_id,
                    correlation_id,
                    at: now,
                    reason_code: None,
                },
            };
            let step = status_flow::transition(
                &mut store,
                &RequestRules::new(Actor::PrivacyOfficer),
                RequestStatus::InProgress,
            )
            .await
            .map_err(staff_transition_error)?;
            let event = AuditEvent::new(
                EventCode::E13,
                audit_code(STARTED_ACTION)?,
                actor,
                ObjectRef::with_uuid(&DATA_SUBJECT_REQUEST_OBJECT, request_id),
            )
            .subject(Subject::care_recipient(care_recipient_id))
            .change(FieldChange::new(
                "status",
                step.from.map(|s| code_value(s.as_str())).transpose()?,
                Some(code_value(step.to.as_str())?),
            ))
            .outcome(Outcome::success())
            .context(&audit_ctx);
            Ok(((), vec![event]))
        })
    })
    .await
    .map_err(audited_error)?;
    Ok(StatusChanged {
        id: request_id,
        status: RequestStatus::InProgress,
        changed_at: now,
    })
}

/// Masukan keputusan. `Debug` manual: tanggapan (PII) tidak pernah tercetak.
pub(super) struct DecideInput<'a> {
    pub(super) decision: Decision,
    pub(super) response: &'a str,
    /// Slot unggah berkas bukti pengerjaan yang sudah diunggah (US-1603 AC7); opsional.
    pub(super) evidence_upload_slot_id: Option<Uuid>,
}

impl fmt::Debug for DecideInput<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecideInput")
            .field("decision", &self.decision)
            .field("evidence", &self.evidence_upload_slot_id.is_some())
            .finish_non_exhaustive()
    }
}

/// US-1603 AC3, AC7: Petugas PDP menyelesaikan atau menolak permintaan yang sedang diproses dengan tanggapan tertulis
/// (dan kode alasan untuk penolakan). Tanggapan tersimpan terenkripsi dan tampil di detail permintaan pasien. Berkas
/// bukti pengerjaan (opsional, AC7) divalidasi sebelum transaksi dan dicatat di transaksi keputusan; keputusan yang gagal
/// membuang berkasnya.
pub(super) async fn decide(
    ctx: &Ctx<'_>,
    storage: &FileStorage,
    principal: &Principal,
    request_id: Uuid,
    input: DecideInput<'_>,
) -> Result<StatusChanged, RequestError> {
    let Some(row) = repo::staff_request(ctx.pool, request_id).await? else {
        return Err(RequestError::NotFound);
    };
    let request_type = DataSubjectRequestType::parse(&row.request_type)
        .ok_or(RequestError::Internal("corrupt_row"))?;
    if input.decision == Decision::Complete && completion_blocked(request_type) {
        return Err(RequestError::Validation(vec![FieldError::new(
            "outcome",
            "erasure_blocked",
            "Permintaan penghapusan belum dapat diselesaikan sampai aturan retensi ditetapkan (US-1605). Tolak dengan \
             alasan kewajiban simpan atau biarkan tetap diproses",
        )]));
    }
    // US-1603 AC6: Selesai atas pembatasan/keberatan membatasi akun pasien. Status pemrosesan ada di akun pemilik, jadi
    // subjek anggota keluarga (atau yang datanya sudah terhapus) belum dapat dinyatakan Selesai; penolakan tetap boleh.
    let restricts = input.decision == Decision::Complete && applies_restriction(request_type);
    if restricts && !subject_is_owner(ctx, row.care_recipient_id).await? {
        return Err(RequestError::Validation(vec![FieldError::new(
            "outcome",
            "restriction_subject_not_account_owner",
            "Pembatasan pemrosesan baru dapat diterapkan pada akun pemiliknya, belum pada anggota keluarga. Tolak \
             dengan alasan atau biarkan tetap diproses",
        )]));
    }
    let text = normalize_response(input.response).map_err(|e| RequestError::Validation(vec![e]))?;
    // Status dibaca ulang di transaksi oleh status-flow; pemeriksaan awal ini hanya menghindari panggilan Transit untuk
    // permintaan yang jelas tidak sedang diproses.
    if RequestStatus::parse(&row.status) != Some(RequestStatus::InProgress) {
        return Err(RequestError::StatusConflict);
    }
    let upload = match input.evidence_upload_slot_id {
        None => None,
        Some(slot) => Some(evidence::validate(ctx, storage, principal, slot).await?),
    };
    let checked = CheckedDecision {
        request_id,
        decision: input.decision,
        restricts,
        text,
        upload: upload.clone(),
    };
    let result = commit_decision(ctx, principal, checked).await;
    if result.is_err()
        && let Some(u) = upload
    {
        evidence::discard(ctx.clock, storage, u).await;
    }
    result
}

/// Keputusan yang masukannya dan berkas buktinya (bila ada) sudah diperiksa. `Debug` tidak diturunkan: memuat
/// tanggapan (PII).
struct CheckedDecision {
    request_id: Uuid,
    decision: Decision,
    /// Selesai atas pembatasan/keberatan: akun pasien dibatasi (AC6).
    restricts: bool,
    text: String,
    upload: Option<Arc<ValidatedUpload>>,
}

/// Sisa keputusan: enkripsi tanggapan (Transit di luar transaksi, KEPUTUSAN-125) lalu satu `in_audited_tx` berisi
/// transisi status, berkas bukti, tanggapan, pembatasan, pemberitahuan, dan E-13.
async fn commit_decision(
    ctx: &Ctx<'_>,
    principal: &Principal,
    checked: CheckedDecision,
) -> Result<StatusChanged, RequestError> {
    let CheckedDecision {
        request_id,
        decision,
        restricts,
        text,
        upload,
    } = checked;
    let now = ctx.clock.now();
    let ip = client_ip(principal)?;
    let data_key_id = {
        let detail = super::dsr_repo::detail(ctx.pool, request_id).await?;
        detail.data_key_id
    };
    let key = open_key(ctx, request_id, data_key_id)
        .await?
        .ok_or(RequestError::Internal("data_key_shredded"))?;
    let response_id = new_id();
    let response_enc = key
        .seal(
            EncryptionContext::DATA_SUBJECT_REQUEST_RESPONSE,
            response_id,
            text.as_bytes(),
        )
        .map_err(crypto_error)?;
    drop((key, text));

    let actor = staff_actor(principal)?;
    let audit_ctx = staff_context(principal, ip);
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    let to = decision.status();
    in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            let target = repo::decision_target(&mut *conn, request_id)
                .await?
                .ok_or(RequestError::NotFound)?;
            if target.data_key_id != data_key_id {
                return Err(RequestError::Internal("data_key_changed"));
            }
            let mut store = RequestStatusStore {
                conn: &mut *conn,
                request_id,
                details: EventDetails {
                    event_id: new_id(),
                    actor: Actor::PrivacyOfficer,
                    actor_account_id: account_id,
                    correlation_id,
                    at: now,
                    reason_code: decision.reason_code(),
                },
            };
            let step =
                status_flow::transition(&mut store, &RequestRules::new(Actor::PrivacyOfficer), to)
                    .await
                    .map_err(staff_transition_error)?;
            let evidence_file_id = match &upload {
                None => None,
                Some(u) => {
                    Some(evidence::record(&mut *conn, &FixedClock::new(now), u, request_id).await?)
                }
            };
            repo::insert_response(
                &mut *conn,
                &NewResponse {
                    id: response_id,
                    created_at: now,
                    created_by: account_id,
                    request_id,
                    response_enc: &response_enc,
                    evidence_file_id,
                    data_key_id,
                },
            )
            .await?;
            let mut events = Vec::with_capacity(2);
            if restricts {
                grant_repo::lock_patient_consent(&mut *conn, target.patient_id)
                    .await
                    .map_err(|_| RequestError::Unavailable)?;
                let change = profile::mark_processing_restricted(
                    &mut *conn,
                    target.patient_id,
                    account_id,
                    now,
                )
                .await
                .map_err(processing_error)?;
                if change.changed() {
                    events.push(restriction_event(
                        RESTRICTED_ACTION,
                        actor.clone(),
                        &RestrictionTarget {
                            patient_id: target.patient_id,
                            care_recipient_id: target.care_recipient_id,
                            request_id,
                        },
                        change,
                        None,
                        &audit_ctx,
                    )?);
                }
            }
            notify_requester(&mut *conn, target.patient_id, request_id, decision, now).await?;
            let action = match decision {
                Decision::Complete => COMPLETED_ACTION,
                Decision::Reject(_) => REJECTED_ACTION,
            };
            let mut event = AuditEvent::new(
                EventCode::E13,
                audit_code(action)?,
                actor,
                ObjectRef::with_uuid(&DATA_SUBJECT_REQUEST_OBJECT, request_id),
            )
            .subject(Subject::care_recipient(target.care_recipient_id))
            .change(FieldChange::new(
                "status",
                step.from.map(|s| code_value(s.as_str())).transpose()?,
                Some(code_value(step.to.as_str())?),
            ));
            if let Some(reason) = decision.reason_code() {
                event = event.change(FieldChange::new(
                    "reason_code",
                    None,
                    Some(code_value(reason)?),
                ));
            }
            if let Some(file_id) = evidence_file_id {
                event = event.change(FieldChange::new(
                    "evidence_file_id",
                    None,
                    Some(Value::Uuid(file_id)),
                ));
            }
            events.insert(0, event.outcome(Outcome::success()).context(&audit_ctx));
            Ok(((), events))
        })
    })
    .await
    .map_err(audited_error)?;
    Ok(StatusChanged {
        id: request_id,
        status: to,
        changed_at: now,
    })
}

/// US-1603 AC3 "pasien menerima tanggapan lewat email dan aplikasi" (matriks EP-10 "Permintaan hak subjek data
/// ditanggapi", lewat US-1001): pemberitahuan ke akun pasien pemohon di transaksi keputusan, sehingga keputusan yang
/// batal tidak memberi tahu dan keputusan yang tersimpan selalu memberi tahu (status-flow menjamin satu keputusan per
/// permintaan). Isi hanya kode kejadian dan ID permintaan, tanpa jenis, alasan, atau teks tanggapan (AB-73). Pasien
/// pemohon yang sudah terhapus tidak diberi tahu (keputusan tetap tersimpan, pola balasan keluhan).
async fn notify_requester(
    conn: &mut PgConnection,
    patient_id: Uuid,
    request_id: Uuid,
    decision: Decision,
    now: OffsetDateTime,
) -> Result<(), RequestError> {
    let account_id = match profile::account_id_of_patient(&mut *conn, patient_id).await {
        Ok(Some(a)) => a,
        Ok(None) => return Ok(()),
        Err(_) => return Err(RequestError::Internal("dsr_decision_recipient")),
    };
    let event = match decision {
        Decision::Complete => NotificationEvent::DataSubjectRequestCompleted,
        Decision::Reject(_) => NotificationEvent::DataSubjectRequestRejected,
    };
    notify_patient(conn, event, account_id, request_id, &FixedClock::new(now))
        .await
        .map_err(|_| RequestError::Internal("dsr_decision_notification"))
}

fn processing_error(e: ProcessingStatusError) -> RequestError {
    match e {
        ProcessingStatusError::Database => RequestError::Unavailable,
        // Pasien pemohon terhapus: tidak ada akun yang dapat dibatasi atau dicabut pembatasannya.
        ProcessingStatusError::NotFound => RequestError::StatusConflict,
        ProcessingStatusError::Corrupt => RequestError::Internal("processing_status_corrupt"),
    }
}

/// `true` bila subjek data `care_recipient_id` adalah pemilik akun yang masih ada (US-1603 AC6: status pemrosesan
/// melekat pada akun pemilik).
async fn subject_is_owner(ctx: &Ctx<'_>, care_recipient_id: Uuid) -> Result<bool, RequestError> {
    Ok(profile::care_recipient_owner(ctx.pool, care_recipient_id)
        .await
        .map_err(profile_error)?
        .is_some_and(|o| o.is_account_owner()))
}

/// Akun dan permintaan yang menjadi dasar pembatasan.
struct RestrictionTarget {
    patient_id: Uuid,
    /// Subjek data permintaan (= penerima layanan pemilik akun).
    care_recipient_id: Uuid,
    request_id: Uuid,
}

/// Event E-13 perubahan status pemrosesan pasien oleh Petugas PDP (US-1603 AC6): kode status sebelum dan sesudah,
/// permintaan dasarnya, dan kode alasan pencabutan bila ada.
fn restriction_event(
    action: &str,
    actor: AuditActor,
    target: &RestrictionTarget,
    change: ProcessingStatusChange,
    lift_reason: Option<RestrictionLiftReason>,
    ctx: &AuditContext,
) -> Result<AuditEvent, RequestError> {
    let mut event = AuditEvent::new(
        EventCode::E13,
        audit_code(action)?,
        actor,
        ObjectRef::with_uuid(&PATIENT_RESTRICTION_OBJECT, target.patient_id),
    )
    .subject(Subject::care_recipient(target.care_recipient_id))
    .change(FieldChange::new(
        "processing_status",
        Some(code_value(change.before.as_str())?),
        Some(code_value(change.after.as_str())?),
    ))
    .change(FieldChange::new(
        "data_subject_request_id",
        None,
        Some(Value::Uuid(target.request_id)),
    ));
    if let Some(r) = lift_reason {
        event = event.change(FieldChange::new(
            "lift_reason",
            None,
            Some(code_value(r.as_str())?),
        ));
    }
    Ok(event.outcome(Outcome::success()).context(ctx))
}

/// Hasil pencabutan pembatasan.
#[derive(Debug, Clone, Copy)]
pub(super) struct RestrictionLifted {
    pub(super) request_id: Uuid,
    pub(super) processing_status: ProcessingStatus,
    pub(super) changed_at: OffsetDateTime,
}

/// US-1603 AC6: Petugas PDP mencabut "Pemrosesan dibatasi" akun pasien lewat permintaan penundaan/pembatasan atau
/// keberatan yang sudah Selesai, atas permintaan pasien atau (untuk keberatan) setelah keberatan diputuskan. Akun
/// kembali ke "Persetujuan ditarik" bila bukti butir persetujuan utama terakhirnya penarikan, selain itu Normal.
/// Permintaan jenis lain, belum Selesai, subjek bukan pemilik akun, atau akun yang tidak sedang dibatasi = `409`
/// `3005` tanpa efek.
pub(super) async fn lift_restriction(
    ctx: &Ctx<'_>,
    principal: &Principal,
    request_id: Uuid,
    reason: RestrictionLiftReason,
) -> Result<RestrictionLifted, RequestError> {
    let now = ctx.clock.now();
    let Some(row) = repo::staff_request(ctx.pool, request_id).await? else {
        return Err(RequestError::NotFound);
    };
    let request_type = DataSubjectRequestType::parse(&row.request_type)
        .ok_or(RequestError::Internal("corrupt_row"))?;
    let status = RequestStatus::parse(&row.status).ok_or(RequestError::Internal("corrupt_row"))?;
    if !applies_restriction(request_type) || status != RequestStatus::Completed {
        return Err(RequestError::StatusConflict);
    }
    if !reason.allowed_for(request_type) {
        return Err(RequestError::Validation(vec![FieldError::new(
            "reason",
            "not_applicable",
            "Alasan \"keberatan sudah diputuskan\" hanya untuk permintaan keberatan",
        )]));
    }
    if !subject_is_owner(ctx, row.care_recipient_id).await? {
        return Err(RequestError::StatusConflict);
    }
    let ip = client_ip(principal)?;
    let actor = staff_actor(principal)?;
    let audit_ctx = staff_context(principal, ip);
    let account_id = principal.account_id();
    let target = RestrictionTarget {
        patient_id: row.patient_id,
        care_recipient_id: row.care_recipient_id,
        request_id,
    };
    let after = in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            grant_repo::lock_patient_consent(&mut *conn, target.patient_id)
                .await
                .map_err(|_| RequestError::Unavailable)?;
            let primary_withdrawn = match withdraw_repo::last_primary_action(
                &mut *conn,
                target.patient_id,
                WITHDRAWABLE_TYPE,
            )
            .await
            .map_err(|_| RequestError::Unavailable)?
            .as_deref()
            {
                None | Some("granted") => false,
                Some("withdrawn") => true,
                Some(_) => return Err(RequestError::Internal("corrupt_row")),
            };
            let change = profile::lift_processing_restriction(
                &mut *conn,
                target.patient_id,
                account_id,
                now,
                primary_withdrawn,
            )
            .await
            .map_err(processing_error)?;
            if !change.changed() {
                // Akun tidak sedang dibatasi (sudah dicabut, mungkin oleh Petugas PDP lain): tanpa tulisan dan event.
                return Err(RequestError::StatusConflict);
            }
            let event = restriction_event(
                RESTRICTION_LIFTED_ACTION,
                actor,
                &target,
                change,
                Some(reason),
                &audit_ctx,
            )?;
            Ok((change.after, vec![event]))
        })
    })
    .await
    .map_err(audited_error)?;
    Ok(RestrictionLifted {
        request_id,
        processing_status: after,
        changed_at: now,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restriction_audit_policy_is_valid() {
        assert!(PATIENT_RESTRICTION_OBJECT.validate().is_ok());
    }

    // trace: US-1603 AC1 (antrean bawaan = belum selesai)
    #[test]
    fn open_queue_covers_received_and_in_progress_only() {
        assert_eq!(
            QueueStatus::Open.statuses(),
            vec!["received".to_owned(), "in_progress".to_owned()]
        );
        assert!(QueueStatus::Open.is_open());
        assert!(QueueStatus::Only(RequestStatus::Received).is_open());
        assert!(!QueueStatus::Only(RequestStatus::Completed).is_open());
        assert!(!QueueStatus::Only(RequestStatus::Rejected).is_open());
    }
}
