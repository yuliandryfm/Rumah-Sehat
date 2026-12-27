//! Kedatangan pendaftaran klinik/lab (US-404; US-1404 AC1-AC2; PRD §3.6 "Pendaftaran klinik dan lab"). Modul kritis T1
//! (gateway integrasi rekanan, ADR-014; audit, ADR-009).
//!
//! - [`apply_partner_status_in_tx`]: sistem rekanan (sistem sendiri atau RME minimalis) mengirim status lewat Partner
//!   Integration API dengan kode check-in yang ditunjukkan pasien. "Check-in" hanya dari "Terkonfirmasi" dan hanya pada
//!   tanggal jadwal di zona waktu jadwal (AC1, AC4); "Selesai" hanya dari "Check-in" (AC2). Kode milik rekanan lain sama
//!   dengan kode yang tidak dikenal (ADR-014 butir 3). Status yang sama dengan status terkini = tanpa perubahan.
//!   Transisi yang tidak diizinkan ditolak dan penolakannya dicatat E-09 hasil gagal (PRD §3.6, US-1404 AC2, AB-36).
//! - [`sweep_registration_attendance`] / [`run_registration_attendance`]: pekerja menjadikan "Check-in" → "Selesai"
//!   pada akhir hari kalender rekanan bila status selesai tidak dikirim (AC2), dan "Terkonfirmasi" → "Pasien tidak
//!   hadir" tanpa refund (RF-03) setelah hari kalender rekanan jadwal berakhir tanpa check-in (KEPUTUSAN-1827), hanya untuk pesanan yang sudah diterima sistem
//!   rekanan, yaitu pesan "pesanan terbayar" (`order_paid`) berstatus `delivered` di outbox integrasi (AC3). Pesanan
//!   yang belum diterima tidak disentuh: US-402 AC3 (RF-18) atau tindak lanjut manual tim RS untuk rekanan tanpa
//!   integrasi.
//!
//! Setiap perubahan status yang benar-benar diterapkan (Check-in, Selesai, Pasien tidak hadir) memberi tahu akun pemilik
//! pesanan di dalam aplikasi saja (`[USER]` KEPUTUSAN-1831, matriks EP-10 "Perubahan status lain") lewat
//! `notification::api::notify_patient` di transaksi transisi yang sama. Jalur tanpa perubahan (`Unchanged`, penolakan,
//! pesanan yang dilewati pekerja) tidak memberi tahu, sehingga kiriman ulang rekanan dan putaran pekerja bersamaan
//! menghasilkan tepat satu notifikasi per transisi (penjaganya kunci `FOR UPDATE` dan versi status). Penerima = akun
//! pasien pemilik pesanan, juga bila penerima layanannya anggota keluarga (pola "Pembayaran berhasil", US-804 AC1);
//! pemilik tanpa akun (dihapus/dianonimkan) = tanpa notifikasi, status tetap berubah.
//!
//! Waktu dari `Clock` (KEPUTUSAN-131); hari kalender dihitung database dari zona waktu salinan jadwal (`appointment.
//! time_zone`, AB-40). Tanpa data pribadi di event dan log (hanya ID, status, dan kode alasan).

use super::attendance_repo::{self as arepo, CheckInRow};
use super::domain::{OrderStatus, RegistrationKind};
use super::error::OrderingError;
use super::payment_link::{PATIENT_ORDER_ENTITY, SystemTransitionError, system_transition};
use super::repo::{OrderStatusStore, RepoError};
use super::service::PATIENT_ORDER_POLICY;
use crate::modules::integration_gateway::api::OutboundMessageType;
use crate::modules::notification::api::{NotificationEvent, notify_patient};
use crate::modules::platform::api as platform;
use crate::modules::profile::api as profile;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, ObjectRef,
    Outcome, Source, SourceComponent, Subject, Value, in_audited_tx,
};
use foundation::{Clock, CorrelationId, FixedClock, Uuid, new_id};
use sqlx::{PgConnection, PgPool};
use status_flow::{TransitionError, TransitionRules};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

const CHECKED_IN_ACTION: &str = "patient_order_checked_in";
const COMPLETED_ACTION: &str = "patient_order_completed";
const NO_SHOW_ACTION: &str = "patient_order_no_show";
const REJECTED_ACTION: &str = "patient_order_status_rejected";

/// Alasan "Selesai" oleh sistem pada akhir hari kalender rekanan (DD A8.2 `reason_code`).
pub const PARTNER_DAY_ENDED: &str = "partner_day_ended";
/// Alasan "Pasien tidak hadir" oleh sistem: hari kalender rekanan jadwal berakhir tanpa check-in (RF-03, KEPUTUSAN-1827).
pub const NO_CHECK_IN: &str = "no_check_in";

/// Status yang dikirim sistem rekanan untuk pendaftaran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartnerReportedStatus {
    /// Pasien datang dan kodenya dipindai/dimasukkan (US-404 AC1).
    CheckedIn,
    /// Layanan selesai (US-404 AC2).
    Completed,
}

impl PartnerReportedStatus {
    const fn target(self) -> OrderStatus {
        match self {
            Self::CheckedIn => OrderStatus::CheckedIn,
            Self::Completed => OrderStatus::Completed,
        }
    }
}

/// Penolakan status rekanan yang dicatat E-09 hasil gagal (pesanan dikenal).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartnerStatusRejection {
    /// Check-in di luar tanggal jadwal (zona waktu jadwal) (US-404 AC4 "tanggal lain").
    NotServiceDay,
    /// Status pesanan tidak mengizinkan transisi ini: belum dibayar, kedaluwarsa, dibatalkan, tidak hadir, atau urutan
    /// salah (US-404 AC4 "pendaftaran yang tidak berlaku"; US-1404 AC2).
    NotAllowed,
}

impl PartnerStatusRejection {
    const fn reason(self) -> &'static str {
        match self {
            Self::NotServiceDay => "not_service_day",
            Self::NotAllowed => "transition_not_allowed",
        }
    }
}

/// Pendaftaran untuk jawaban ke rekanan: hanya data milik rekanan itu (tanpa data pribadi, tanpa harga).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartnerRegistrationView {
    /// Nomor pesanan Ruang Sehat.
    pub order_number: String,
    /// Kode status terkini (`checked_in`, `completed`, ...).
    pub status: &'static str,
    /// ID layanan di sistem rekanan.
    pub service_external_id: String,
    /// ID slot di sistem rekanan.
    pub slot_external_id: String,
    /// Mulai jadwal.
    pub scheduled_start_at: OffsetDateTime,
    /// Akhir jadwal.
    pub scheduled_end_at: OffsetDateTime,
    /// Zona waktu jadwal (IANA).
    pub time_zone: String,
}

/// Hasil penerapan status rekanan di transaksi pemanggil.
#[derive(Debug)]
pub enum PartnerStatusResult {
    /// Status berubah; event E-09 hasil berhasil.
    Changed {
        /// Pendaftaran sesudah perubahan.
        view: PartnerRegistrationView,
        /// Event E-09.
        event: AuditEvent,
    },
    /// Status yang dikirim sama dengan status terkini; tanpa event.
    Unchanged {
        /// Pendaftaran terkini.
        view: PartnerRegistrationView,
    },
    /// Ditolak; event E-09 hasil gagal wajib ditulis pemanggil (transaksi tanpa perubahan lain).
    Rejected {
        /// Alasan penolakan.
        rejection: PartnerStatusRejection,
        /// Event E-09 hasil gagal.
        event: AuditEvent,
    },
}

/// Galat penerapan status rekanan tanpa event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartnerStatusError {
    /// Kode tidak ada atau milik pesanan rekanan lain (jawaban sama, ADR-014 butir 3).
    UnknownCode,
    /// Sementara (database, persaingan): rekanan mengirim ulang dengan kunci yang sama.
    Unavailable,
    /// Galat tak terduga.
    Internal(&'static str),
}

/// Rekanan menjadikan pendaftaran "Check-in" (PRD §3.6: dari "Terkonfirmasi", aktor Rekanan).
struct PartnerChecksIn;

impl TransitionRules<OrderStatus> for PartnerChecksIn {
    fn allows(&self, from: Option<OrderStatus>, to: OrderStatus) -> bool {
        matches!(
            (from, to),
            (Some(OrderStatus::Confirmed), OrderStatus::CheckedIn)
        )
    }
}

/// "Check-in" → "Selesai" (PRD §3.6: aktor Rekanan atau sistem di akhir hari kalender rekanan).
struct CheckedInCompletes;

impl TransitionRules<OrderStatus> for CheckedInCompletes {
    fn allows(&self, from: Option<OrderStatus>, to: OrderStatus) -> bool {
        matches!(
            (from, to),
            (Some(OrderStatus::CheckedIn), OrderStatus::Completed)
        )
    }
}

/// Sistem menjadikan "Terkonfirmasi" → "Pasien tidak hadir" (PRD §3.6, RF-03).
struct SystemMarksNoShow;

impl TransitionRules<OrderStatus> for SystemMarksNoShow {
    fn allows(&self, from: Option<OrderStatus>, to: OrderStatus) -> bool {
        matches!(
            (from, to),
            (Some(OrderStatus::Confirmed), OrderStatus::PatientNoShow)
        )
    }
}

/// Kode check-in dari sistem rekanan: 8 karakter alfabet kode (tanpa I, L, O, U), boleh huruf kecil dan boleh dengan
/// satu tanda hubung di tengah seperti tampilan `XXXX-XXXX` (US-403). `None` = bentuk tidak sah.
pub fn normalize_check_in_code(raw: &str) -> Option<String> {
    let compact: String = match raw.len() {
        8 => raw.to_owned(),
        9 if raw.as_bytes().get(4) == Some(&b'-') => {
            let (head, tail) = raw.split_at(4);
            format!("{head}{}", tail.get(1..)?)
        }
        _ => return None,
    };
    let upper = compact.to_ascii_uppercase();
    upper
        .bytes()
        .all(|b| {
            b.is_ascii_digit()
                || (b.is_ascii_uppercase() && !matches!(b, b'I' | b'L' | b'O' | b'U'))
        })
        .then_some(upper)
}

/// Galat pemberitahuan pemilik pesanan (tanpa isi): transaksi transisi dibatalkan dan dicoba lagi.
struct NoticeFailed;

/// Memberi tahu akun pemilik pesanan `order_id` (pasien `patient_id`) atas `event` di transaksi `conn` transisi itu
/// (KEPUTUSAN-1831). Panggil hanya sesudah transisi benar-benar diterapkan. Pemilik tanpa akun = tanpa notifikasi.
async fn notify_owner(
    conn: &mut PgConnection,
    patient_id: Uuid,
    order_id: Uuid,
    event: NotificationEvent,
    now: OffsetDateTime,
) -> Result<(), NoticeFailed> {
    let Some(account_id) = profile::account_id_of_patient(&mut *conn, patient_id)
        .await
        .map_err(|_| NoticeFailed)?
    else {
        return Ok(());
    };
    notify_patient(conn, event, account_id, order_id, &FixedClock::new(now))
        .await
        .map_err(|_| NoticeFailed)
}

fn code(v: &str) -> Result<Code, PartnerStatusError> {
    Code::new(v).map_err(|_| PartnerStatusError::Internal("audit_code"))
}

fn status_value(s: OrderStatus) -> Result<Value, PartnerStatusError> {
    Value::code(s.as_str()).map_err(|_| PartnerStatusError::Internal("audit_value"))
}

fn view_of(row: &CheckInRow, status: OrderStatus) -> PartnerRegistrationView {
    PartnerRegistrationView {
        order_number: row.order_number.clone(),
        status: status.as_str(),
        service_external_id: row.service_external_id.clone(),
        slot_external_id: row.slot_external_id.clone(),
        scheduled_start_at: row.scheduled_start_at,
        scheduled_end_at: row.scheduled_end_at,
        time_zone: row.time_zone.clone(),
    }
}

#[allow(clippy::too_many_arguments)] // satu titik pembuatan event rekanan; semua argumen wajib
fn partner_event(
    action: &'static str,
    outcome: Outcome,
    partner_id: Uuid,
    context: &AuditContext,
    row: &CheckInRow,
    version: Option<i32>,
    from: OrderStatus,
    to: OrderStatus,
) -> Result<AuditEvent, PartnerStatusError> {
    let mut object = ObjectRef::with_uuid(&PATIENT_ORDER_POLICY, row.order_id);
    if let Some(v) = version {
        object = object.version(v);
    }
    let mut e = AuditEvent::new(
        EventCode::E09,
        code(action)?,
        Actor::partner_system(partner_id),
        object,
    )
    .tenant(partner_id)
    .outcome(outcome)
    .context(context)
    .change(FieldChange::new(
        "status",
        Some(status_value(from)?),
        Some(status_value(to)?),
    ));
    if let Some(cr) = row.care_recipient_id {
        e = e.subject(Subject::care_recipient(cr));
    }
    Ok(e)
}

fn rejected(
    rejection: PartnerStatusRejection,
    partner_id: Uuid,
    context: &AuditContext,
    row: &CheckInRow,
    current: OrderStatus,
    requested: OrderStatus,
) -> Result<PartnerStatusResult, PartnerStatusError> {
    let event = partner_event(
        REJECTED_ACTION,
        Outcome::failure(code(rejection.reason())?),
        partner_id,
        context,
        row,
        None,
        current,
        requested,
    )?;
    Ok(PartnerStatusResult::Rejected { rejection, event })
}

fn transition_failure(e: TransitionError<OrderStatus, RepoError>) -> PartnerStatusError {
    match e {
        TransitionError::Contended | TransitionError::Store(RepoError::Unavailable) => {
            PartnerStatusError::Unavailable
        }
        _ => PartnerStatusError::Internal("partner_status_transition"),
    }
}

/// Menerapkan status `reported` dari rekanan `partner_id` untuk pendaftaran berkode check-in `check_in_code` (sudah
/// dinormalkan [`normalize_check_in_code`]) di transaksi `conn` milik pemanggil (gateway integrasi, sesudah baris
/// rekanan dikunci dan kunci idempotensi diperiksa). Proyeksi status pesanan dikunci `FOR UPDATE`, sehingga dua pesan
/// untuk pesanan yang sama berurutan; status yang tersimpan lebih dulu berlaku (AB-36).
pub async fn apply_partner_status_in_tx(
    conn: &mut PgConnection,
    partner_id: Uuid,
    check_in_code: &str,
    reported: PartnerReportedStatus,
    now: OffsetDateTime,
    correlation_id: CorrelationId,
    context: &AuditContext,
) -> Result<PartnerStatusResult, PartnerStatusError> {
    let row = arepo::lock_by_check_in_code(&mut *conn, partner_id, check_in_code, now)
        .await
        .map_err(|e| match e {
            RepoError::Unavailable => PartnerStatusError::Unavailable,
            _ => PartnerStatusError::Internal("check_in_lookup"),
        })?
        .ok_or(PartnerStatusError::UnknownCode)?;
    let current =
        OrderStatus::parse(&row.status).ok_or(PartnerStatusError::Internal("order_status"))?;
    let kind = RegistrationKind::parse(&row.order_kind)
        .ok_or(PartnerStatusError::Internal("order_kind"))?;
    let target = reported.target();
    if current == target {
        return Ok(PartnerStatusResult::Unchanged {
            view: view_of(&row, current),
        });
    }
    let (allowed, action, notice) = match reported {
        PartnerReportedStatus::CheckedIn => (
            PartnerChecksIn.allows(Some(current), target),
            CHECKED_IN_ACTION,
            NotificationEvent::RegistrationCheckedIn,
        ),
        PartnerReportedStatus::Completed => (
            CheckedInCompletes.allows(Some(current), target),
            COMPLETED_ACTION,
            NotificationEvent::RegistrationCompleted,
        ),
    };
    if !allowed {
        return rejected(
            PartnerStatusRejection::NotAllowed,
            partner_id,
            context,
            &row,
            current,
            target,
        );
    }
    if reported == PartnerReportedStatus::CheckedIn && !row.same_day {
        return rejected(
            PartnerStatusRejection::NotServiceDay,
            partner_id,
            context,
            &row,
            current,
            target,
        );
    }
    let mut store = OrderStatusStore {
        conn: &mut *conn,
        order_id: row.order_id,
        order_kind: kind.as_str(),
        event_id: new_id(),
        actor_account_id: None,
        actor_partner_id: Some(partner_id),
        reason_code: None,
        correlation_id,
        at: now,
    };
    let step = match reported {
        PartnerReportedStatus::CheckedIn => {
            status_flow::transition(&mut store, &PartnerChecksIn, target).await
        }
        PartnerReportedStatus::Completed => {
            status_flow::transition(&mut store, &CheckedInCompletes, target).await
        }
    }
    .map_err(transition_failure)?;
    notify_owner(&mut *conn, row.patient_id, row.order_id, notice, now)
        .await
        .map_err(|NoticeFailed| PartnerStatusError::Unavailable)?;
    let event = partner_event(
        action,
        Outcome::success(),
        partner_id,
        context,
        &row,
        Some(step.version),
        current,
        target,
    )?;
    Ok(PartnerStatusResult::Changed {
        view: view_of(&row, target),
        event,
    })
}

// ---------------------------------------------------------------- pekerja penutup (AC2 akhir hari, AC3)

/// Pengaturan pekerja (angka teknis, bukan parameter bisnis).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttendanceSweepSettings {
    /// Jeda antar-putaran. Status "Selesai"/"Pasien tidak hadir" dapat terlambat paling lama selama jeda ini.
    pub interval: Duration,
    /// Pesanan paling banyak per halaman kandidat.
    pub batch: i64,
    /// Halaman kandidat "Pasien tidak hadir" paling banyak per putaran (pesanan yang belum diterima rekanan tetap
    /// "Terkonfirmasi" dan ikut terpindai; batas ini menjaga satu putaran tetap pendek).
    pub max_pages: usize,
}

impl AttendanceSweepSettings {
    /// Satu putaran per menit, 200 pesanan per halaman, paling banyak 50 halaman.
    pub const DEFAULT: Self = Self {
        interval: Duration::from_secs(60),
        batch: 200,
        max_pages: 50,
    };
}

/// Hasil satu putaran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AttendanceSweepReport {
    /// "Check-in" → "Selesai" pada akhir hari kalender rekanan.
    pub completed: usize,
    /// "Terkonfirmasi" → "Pasien tidak hadir".
    pub no_show: usize,
    /// Dilewati tanpa efek (sudah berubah atau sedang dipegang transaksi lain).
    pub skipped: usize,
    /// Gagal diproses (dicoba lagi putaran berikutnya).
    pub failed: usize,
}

enum Fail {
    Skip,
    Error(OrderingError),
}

fn system_error(e: SystemTransitionError) -> Fail {
    match e {
        SystemTransitionError::NotAllowed => Fail::Skip,
        SystemTransitionError::Unavailable => Fail::Error(OrderingError::Database),
        SystemTransitionError::Corrupt => Fail::Error(OrderingError::Internal("order_corrupt")),
    }
}

fn lock_error(e: RepoError) -> Fail {
    match e {
        RepoError::Unavailable => Fail::Error(OrderingError::Database),
        _ => Fail::Error(OrderingError::Internal("attendance_lock")),
    }
}

/// Jenis keputusan pekerja.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Closure {
    /// AC2: akhir hari kalender rekanan.
    DayEnded,
    /// AC3: hari kalender rekanan jadwal berakhir tanpa check-in (KEPUTUSAN-1827), pesanan sudah diterima rekanan.
    NoShow,
}

/// Satu pesanan, satu transaksi beraudit (pelaku sistem). `Ok(true)` = status berubah, `Ok(false)` = dilewati.
async fn close_one(
    pool: &PgPool,
    clock: &dyn Clock,
    order_id: Uuid,
    closure: Closure,
) -> Result<bool, OrderingError> {
    let now = clock.now();
    let correlation_id = CorrelationId::new();
    let context = AuditContext::new(correlation_id, Source::component(SourceComponent::Worker));
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let eligible = match closure {
                Closure::DayEnded => {
                    arepo::lock_day_ended_check_in(&mut *conn, order_id, now).await
                }
                Closure::NoShow => arepo::lock_ended_unchecked(&mut *conn, order_id, now).await,
            }
            .map_err(lock_error)?;
            if !eligible {
                return Err(Fail::Skip);
            }
            let (event, locked) = match closure {
                Closure::DayEnded => {
                    system_transition(
                        &mut *conn,
                        order_id,
                        &CheckedInCompletes,
                        OrderStatus::Completed,
                        Some(PARTNER_DAY_ENDED),
                        correlation_id,
                        COMPLETED_ACTION,
                        &context,
                        now,
                    )
                    .await
                }
                Closure::NoShow => {
                    system_transition(
                        &mut *conn,
                        order_id,
                        &SystemMarksNoShow,
                        OrderStatus::PatientNoShow,
                        Some(NO_CHECK_IN),
                        correlation_id,
                        NO_SHOW_ACTION,
                        &context,
                        now,
                    )
                    .await
                }
            }
            .map_err(system_error)?;
            let notice = match closure {
                Closure::DayEnded => NotificationEvent::RegistrationCompleted,
                Closure::NoShow => NotificationEvent::RegistrationNoShow,
            };
            notify_owner(&mut *conn, locked.patient_id, order_id, notice, now)
                .await
                .map_err(|NoticeFailed| Fail::Error(OrderingError::Database))?;
            Ok(((), vec![event]))
        })
    })
    .await;
    match result {
        Ok(()) => Ok(true),
        Err(AuditedTxError::Work(Fail::Skip)) => Ok(false),
        Err(AuditedTxError::Work(Fail::Error(e))) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(OrderingError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(OrderingError::Database),
    }
}

fn tally(
    report: &mut AttendanceSweepReport,
    closure: Closure,
    r: Result<bool, OrderingError>,
    id: Uuid,
) {
    match r {
        Ok(true) if closure == Closure::DayEnded => report.completed += 1,
        Ok(true) => report.no_show += 1,
        Ok(false) => report.skipped += 1,
        Err(e) => {
            tracing::warn!(patient_order_id = %id, error = %e, "registration_attendance_order_failed");
            report.failed += 1;
        }
    }
}

/// Pesanan di `ids` yang pesan "pesanan terbayar"-nya sudah diterima sistem rekanan (pesan keluar terakhir pesanan
/// berjenis `order_paid` dan berstatus `delivered`, ADR-014 butir 4).
async fn received_by_partner(pool: &PgPool, ids: &[Uuid]) -> Result<HashSet<Uuid>, OrderingError> {
    let paid = OutboundMessageType::OrderPaid.as_str();
    Ok(
        platform::latest_integration_messages(pool, PATIENT_ORDER_ENTITY, ids)
            .await
            .map_err(|_| OrderingError::Database)?
            .into_iter()
            .filter(|m| m.message_type == paid && m.status == "delivered")
            .map(|m| m.entity_id)
            .collect(),
    )
}

/// Satu putaran pada jam `clock` (lihat dokumentasi modul). Galat hanya untuk kegagalan membaca kandidat; kegagalan
/// satu pesanan dicatat di [`AttendanceSweepReport::failed`] dan dicoba lagi putaran berikutnya.
pub async fn sweep_registration_attendance(
    pool: &PgPool,
    clock: &dyn Clock,
    settings: AttendanceSweepSettings,
) -> Result<AttendanceSweepReport, OrderingError> {
    let batch = settings.batch.max(1);
    let mut report = AttendanceSweepReport::default();
    let now = clock.now();
    for id in arepo::day_ended_check_ins(pool, now, batch)
        .await
        .map_err(|_| OrderingError::Database)?
    {
        let r = close_one(pool, clock, id, Closure::DayEnded).await;
        tally(&mut report, Closure::DayEnded, r, id);
    }
    let mut after = None;
    for _ in 0..settings.max_pages.max(1) {
        let page = arepo::ended_unchecked_orders(pool, now, after, batch)
            .await
            .map_err(|_| OrderingError::Database)?;
        let Some(last) = page.last().copied() else {
            break;
        };
        let ids: Vec<Uuid> = page.iter().map(|(_, id)| *id).collect();
        let received = received_by_partner(pool, &ids).await?;
        for id in ids.into_iter().filter(|id| received.contains(id)) {
            let r = close_one(pool, clock, id, Closure::NoShow).await;
            tally(&mut report, Closure::NoShow, r, id);
        }
        if i64::try_from(page.len()).unwrap_or(i64::MAX) < batch {
            break;
        }
        after = Some(last);
    }
    Ok(report)
}

/// Perulangan pekerja sampai proses berhenti; galat putaran hanya dicatat.
pub async fn run_registration_attendance(
    pool: PgPool,
    clock: Arc<dyn Clock>,
    settings: AttendanceSweepSettings,
) {
    loop {
        match sweep_registration_attendance(&pool, clock.as_ref(), settings).await {
            Ok(r) if r.completed > 0 || r.no_show > 0 || r.skipped > 0 || r.failed > 0 => {
                tracing::info!(
                    completed = r.completed,
                    no_show = r.no_show,
                    skipped = r.skipped,
                    failed = r.failed,
                    "registration_attendance_round"
                );
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "registration_attendance_round_failed"),
        }
        tokio::time::sleep(settings.interval).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-403 tampilan XXXX-XXXX, skema fisik §8 alfabet tanpa I/L/O/U; US-404 AC4
    #[test]
    fn check_in_code_accepts_display_form_and_lowercase_only() {
        assert_eq!(
            normalize_check_in_code("AB23CD45").as_deref(),
            Some("AB23CD45")
        );
        assert_eq!(
            normalize_check_in_code("ab23-cd45").as_deref(),
            Some("AB23CD45")
        );
        for bad in [
            "",
            "AB23CD4",
            "AB23CD456",
            "AB2-3CD45",
            "AB23CD4I",
            "AB23 CD4",
            "AB23CDO5",
            "ÄB23CD4",
        ] {
            assert_eq!(normalize_check_in_code(bad), None, "{bad}");
        }
    }

    // trace: PRD §3.6 "Pendaftaran klinik dan lab" (Check-in hanya dari Terkonfirmasi; Selesai hanya dari Check-in;
    // Pasien tidak hadir hanya dari Terkonfirmasi)
    #[test]
    fn rules_follow_the_prd_transition_table() {
        for from in OrderStatus::ALL {
            assert_eq!(
                PartnerChecksIn.allows(Some(from), OrderStatus::CheckedIn),
                from == OrderStatus::Confirmed
            );
            assert_eq!(
                CheckedInCompletes.allows(Some(from), OrderStatus::Completed),
                from == OrderStatus::CheckedIn
            );
            assert_eq!(
                SystemMarksNoShow.allows(Some(from), OrderStatus::PatientNoShow),
                from == OrderStatus::Confirmed
            );
        }
        assert!(!PartnerChecksIn.allows(None, OrderStatus::CheckedIn));
    }
}
