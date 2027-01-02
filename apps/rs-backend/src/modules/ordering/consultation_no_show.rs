//! Ketidakhadiran sesi konsultasi online ditangani otomatis (US-307 AC1–AC3; PRD §3.5 "batas ketidakhadiran", §3.6
//! konsultasi online, RF-03, RF-04; ADR-038 butir 9), dan sesi yang durasinya habis dengan kedua pihak pernah bergabung
//! menjadi "Selesai" (US-305 AC4, US-306 AC3). Modul kritis T1 (status pesanan, refund, kewajiban rekanan, audit).
//!
//! Pekerja (`rs-backend worker`) menyapu pesanan konsultasi "Terkonfirmasi"/"Berlangsung" per halaman (urut ID), menyaring
//! yang sesinya sudah mulai dan sudah berakhir atau belum dihadiri kedua pihak (`consultation::api`), lalu per pesanan
//! satu transaksi beraudit ([`close_consultation_no_show`]):
//! 1. proyeksi status dikunci `FOR UPDATE SKIP LOCKED`: kunci yang sama dengan masuk ruang sesi (`consultation_room`)
//!    dan penerima pembayaran, sehingga bergabung yang bersamaan berurutan dengan job. Sedang dipegang transaksi lain =
//!    dilewati tanpa efek dan dinilai ulang putaran berikutnya (sesudah bergabung itu tersimpan);
//! 2. jam aplikasi dibaca **sesudah** kunci; status, sesi, tangkapan dana, PB-02/PB-03 dari snapshot harga terkunci
//!    percobaan yang dibayar (ADR-038 butir 4, AB-17), waktu "Terkonfirmasi", dan kehadiran (baris `joined` pertama per
//!    peran dengan jam servernya, DD A9.2) dibaca di bawah kunci. Pihak **hadir** = bergabung pertama sebelum batas
//!    pihak itu (PRD US-307 "belum bergabung saat batas habis"); bergabung sesudah batas tidak dihitung hadir, walau
//!    barisnya tersimpan sebelum job berjalan;
//! 3. batas: `A = max(jadwal mulai, terkonfirmasi)`; tenaga kesehatan `min(A + PB-03, akhir)`, pasien
//!    `min(A + PB-02, akhir)` ([`super::consultation_domain::no_show_verdict`]);
//!    - tenaga kesehatan belum bergabung saat batasnya habis (juga bila keduanya tidak bergabung, AC3): "Tenaga kesehatan
//!      tidak hadir" (alasan `rf_04`, E-09) + refund RF-04 seluruh pembayaran lewat mesin refund yang sama dengan
//!      pembatalan pasien (`payment::api`, E-08, kewajiban klinik penaung "Terbuka") + pasien diberi tahu "refund dibuat"
//!      (email dan di dalam aplikasi, matriks EP-10 "... tenaga kesehatan tidak hadir, refund dibuat") di transaksi itu;
//!    - tenaga kesehatan sudah bergabung, pasien belum saat batas pasien habis (AC2): "Pasien tidak hadir" (alasan
//!      `rf_03`, E-09) tanpa refund; pasien diberi tahu di dalam aplikasi (`consultation_patient_no_show`);
//!    - kedua pihak hadir dan durasi habis (sejak tepat akhir jadwal,
//!      [`super::consultation_domain::session_completion_due`]): "Selesai" (alasan `duration_elapsed`, E-09
//!      `patient_order_completed`, hanya dari "Berlangsung"; US-305 AC4, US-306 AC3) tanpa refund dan tanpa notifikasi
//!      (PRD §3.6 dan matriks EP-10 tidak menuntutnya);
//!    - selain itu (batas atau durasi belum habis): tanpa efek;
//! 4. setiap status akhir di atas: kedua DEK sesi diberi acuan retensi (`consultation_chat`/`consultation_clinical`, ADR-038 butir 5: sesi yang
//!    pernah dikonfirmasi berpindah ke status akhir). Slot tetap terpesan (riwayat; waktunya sudah lewat).
//!
//! Idempoten: status hanya maju dan dinilai di bawah kunci, jadi putaran ulang atau dua instans worker bersamaan
//! menghasilkan satu transisi, satu refund (UQ refund per pesanan dan per penerimaan dana, AB-36), dan satu notifikasi.
//! Gagal-tertutup: PB-02/PB-03 tidak ada atau rusak di snapshot = pesanan tidak diproses, log
//! `consultation_no_show_pb_missing` (tanpa angka bawaan). Waktu dari `Clock` (KEPUTUSAN-131). Tanpa data pribadi di
//! event dan log (hanya ID, status, dan kode alasan).
//!
//! Batas pindaian: calon = pesanan terbuka yang sesinya sudah mulai (penyaring `consultation::api`, tanpa melihat
//! kehadiran, karena bergabung sesudah batas tetap ketidakhadiran). Pesanan "Berlangsung" yang kedua pihaknya hadir
//! keluar dari himpunan pesanan terbuka begitu sesinya berakhir (menjadi "Selesai"), sehingga sesi yang lama berlalu
//! tidak menumpuk; yang tersisa hanya sesi yang sedang berjalan, pesanan terkonfirmasi yang belum mulai (disaring murah),
//! dan pesanan yang gagal-tertutup (PB tidak ada di snapshot, dicatat log setiap putaran). Pesanan terkonfirmasi yang
//! belum mulai tetap ikut dipindai per halaman (urut ID), jadi putaran melanjutkan dari posisi putaran sebelumnya
//! ([`NoShowSweepCursor`], di memori) dan kembali ke awal sesudah halaman habis: setiap pesanan terbuka dinilai walau
//! jumlahnya melebihi `batch × max_pages`.
//!
//! Sakelar: pekerja hanya dijalankan bila `CONSULTATION_NO_SHOW_ENABLED` menyala (bawaan mati, ditolak di production;
//! `config::WorkerConfig`). Gerbang keras: jalur bergabung tenaga kesehatan belum ada (TD-2859), sehingga pekerja yang
//! menyala akan menjadikan setiap sesi "Tenaga kesehatan tidak hadir" dengan refund RF-04 yang immutable.
//!
//! Belum di sini: pemberitahuan ke tenaga kesehatan (kanal TD-1003/TD-1780) dan ruang chat baca-saja sesudah sesi
//! berakhir (modul chat belum ada; ruang sesi sudah menolak masuk sejak akhir jadwal, `3005`).

use super::cancel_paid::{refund_error, transition_error};
use super::consultation_domain::{
    AttendanceFacts, CONSULTATION_KIND, ConsultationStatus, NoShow, SystemCompletesSession,
    SystemMarksHealthWorkerNoShow, SystemMarksPatientNoShow, no_show_verdict,
    session_completion_due,
};
use super::consultation_repo as crepo;
use super::error::OrderingError;
use super::payment_link::status_event;
use super::payment_repo as prepo;
use super::repo::{OrderStatusStore, RepoError};
use super::service::{parameter_duration, repo_err};
use crate::modules::consultation::api::{self as consultation, Attendance, Session};
use crate::modules::notification::api::{NotificationEvent, notify_patient};
use crate::modules::payment::api::{self as payment, AutomaticRefund, LockedPriceFacts};
use crate::modules::platform::api as platform;
use crate::modules::profile::api as profile;
use audit::{AuditContext, AuditEvent, AuditedTxError, Source, SourceComponent, in_audited_tx};
use foundation::{Clock, CorrelationId, FixedClock, Uuid, new_id};
use sqlx::{PgConnection, PgPool};
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

/// Alasan "Tenaga kesehatan tidak hadir" (`order_status_event.reason_code` = kasus refund, DD A8.2).
pub const REASON_HEALTH_WORKER_NO_SHOW: &str = "rf_04";
/// Alasan "Pasien tidak hadir" (RF-03, tanpa refund).
pub const REASON_PATIENT_NO_SHOW: &str = "rf_03";
/// Alasan "Selesai": durasi sesi habis dan kedua pihak pernah bergabung (US-305 AC4, US-306 AC3).
pub const REASON_SESSION_COMPLETED: &str = "duration_elapsed";
const HEALTH_WORKER_NO_SHOW_ACTION: &str = "patient_order_health_worker_no_show";
const PATIENT_NO_SHOW_ACTION: &str = "patient_order_no_show";
const COMPLETED_ACTION: &str = "patient_order_completed";

/// Hasil penilaian satu pesanan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoShowOutcome {
    /// "Tenaga kesehatan tidak hadir" + refund RF-04 (`refund_created` = refund benar-benar dibuat).
    HealthWorkerNoShow {
        /// Refund RF-04 dibuat (salah hanya bila total pembayaran Rp0).
        refund_created: bool,
    },
    /// "Pasien tidak hadir" tanpa refund.
    PatientNoShow,
    /// "Selesai": durasi habis dan kedua pihak pernah bergabung.
    Completed,
    /// Tanpa efek: bukan lagi Terkonfirmasi/Berlangsung, batas atau durasi belum habis, atau sedang dikunci transaksi
    /// lain.
    Untouched,
}

/// Galat di dalam transaksi.
enum Fail {
    /// Tanpa efek (lihat [`NoShowOutcome::Untouched`]).
    Skip,
    Order(OrderingError),
}

impl From<OrderingError> for Fail {
    fn from(e: OrderingError) -> Self {
        Self::Order(e)
    }
}

fn db<E>(_: E) -> OrderingError {
    OrderingError::Database
}

/// PB-02 dan PB-03 dari snapshot harga terkunci `lock_id` (lingkup kosong, ADR-038 butir 4). Tidak ada atau rusak =
/// `Unavailable` dengan log galat (gagal-tertutup, tanpa angka bawaan dan tanpa membaca nilai sekarang).
async fn locked_windows(
    conn: &mut PgConnection,
    order_id: Uuid,
    lock_id: Uuid,
) -> Result<(time::Duration, time::Duration), OrderingError> {
    let rows = crepo::snapshot_of_lock(conn, lock_id)
        .await
        .map_err(repo_err)?;
    let find = |code: &str| {
        rows.iter()
            .find(|r| r.param_code == code && r.scope_key.is_empty())
            .and_then(|r| {
                platform::ParameterUnit::parse(&r.unit)
                    .and_then(|u| parameter_duration(r.value_number, u))
            })
    };
    match (find("pb_02"), find("pb_03")) {
        (Some(pb_02), Some(pb_03)) => Ok((pb_02, pb_03)),
        _ => {
            tracing::error!(patient_order_id = %order_id, "consultation_no_show_pb_missing");
            Err(OrderingError::Unavailable)
        }
    }
}

/// Refund RF-04 seluruh pembayaran untuk pesanan yang baru "Tenaga kesehatan tidak hadir" di transaksi `conn`.
async fn refund_whole_payment(
    conn: &mut PgConnection,
    order_id: Uuid,
    partner_id: Uuid,
    funds: payment::CapturedFunds,
    correlation_id: CorrelationId,
    context: &AuditContext,
    now: OffsetDateTime,
) -> Result<Option<Vec<AuditEvent>>, OrderingError> {
    let lock = prepo::lock_refund_facts(&mut *conn, order_id, funds.order_price_lock_id)
        .await
        .map_err(repo_err)?
        .ok_or(OrderingError::Internal("capture_without_price_lock"))?;
    let plan = payment::plan_partner_cause_full_refund(LockedPriceFacts {
        service_partner_total_idr: lock.service_partner_total_idr,
        service_margin_total_idr: lock.service_margin_total_idr,
        service_price_total_idr: lock.service_price_total_idr,
        shipping_fee_idr: lock.shipping_fee_idr,
        transaction_fee_idr: lock.transaction_fee_idr,
        total_idr: lock.total_idr,
    })
    .map_err(|_| {
        tracing::error!(patient_order_id = %order_id, "consultation_no_show_refund_plan_refused");
        OrderingError::Internal("refund_plan")
    })?;
    let Some(plan) = plan else {
        return Ok(None);
    };
    let created = payment::create_health_worker_no_show_refund_in_tx(
        &mut *conn,
        AutomaticRefund {
            order_id,
            partner_id,
            funds,
            plan,
        },
        correlation_id,
        context,
        now,
    )
    .await
    .map_err(|e| {
        tracing::error!(patient_order_id = %order_id, error = %e, "consultation_no_show_refund_failed");
        refund_error(e)
    })?;
    Ok(Some(created.events))
}

/// Memberi tahu akun pemilik pesanan `order_id` (pasien `patient_id`) di dalam aplikasi; pemilik tanpa akun = tanpa
/// notifikasi, status tetap berubah (pola `attendance::notify_owner`).
async fn notify_patient_no_show(
    conn: &mut PgConnection,
    patient_id: Uuid,
    order_id: Uuid,
    now: OffsetDateTime,
) -> Result<(), OrderingError> {
    let Some(account_id) = profile::account_id_of_patient(&mut *conn, patient_id)
        .await
        .map_err(db)?
    else {
        return Ok(());
    };
    notify_patient(
        conn,
        NotificationEvent::ConsultationPatientNoShow,
        account_id,
        order_id,
        &FixedClock::new(now),
    )
    .await
    .map_err(db)
}

/// Fakta kehadiran sesi pesanan `order_id` (kehadiran `attendance` sudah dibaca di bawah kunci): batas dari PB-02/PB-03
/// snapshot harga terkunci `lock_id` dan waktu "Terkonfirmasi".
async fn attendance_facts(
    conn: &mut PgConnection,
    order_id: Uuid,
    session: &Session,
    attendance: Attendance,
    lock_id: Uuid,
) -> Result<AttendanceFacts, OrderingError> {
    let (pb_02, pb_03) = locked_windows(&mut *conn, order_id, lock_id).await?;
    let confirmed_at = crepo::confirmed_at(&mut *conn, order_id)
        .await
        .map_err(repo_err)?
        .ok_or(OrderingError::Internal("confirmed_event_missing"))?;
    Ok(AttendanceFacts {
        scheduled_start_at: session.scheduled_start_at,
        scheduled_end_at: session.scheduled_end_at,
        confirmed_at,
        pb_02,
        pb_03,
        health_worker_joined_at: attendance.health_worker_joined_at,
        patient_joined_at: attendance.patient_joined_at,
    })
}

/// Akhir yang ditetapkan job untuk satu pesanan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    NoShow(NoShow),
    Completed,
}

/// Menilai dan (bila batas habis) menutup satu pesanan konsultasi `order_id` dalam satu transaksi beraudit pelaku sistem
/// (lihat dokumentasi modul). Aman dipanggil berulang dan bersamaan. `Err(OrderingError::Unavailable)` = PB tidak ada di
/// snapshot (tanpa efek).
pub async fn close_consultation_no_show(
    pool: &PgPool,
    clock: Arc<dyn Clock>,
    order_id: Uuid,
) -> Result<NoShowOutcome, OrderingError> {
    let correlation_id = CorrelationId::new();
    let context = AuditContext::new(correlation_id, Source::component(SourceComponent::Worker));
    let tx_clock = Arc::clone(&clock);
    let result = in_audited_tx(pool, clock.as_ref(), move |conn| {
        Box::pin(async move {
            let Some(locked) = crepo::lock_consultation_skip_locked(&mut *conn, order_id)
                .await
                .map_err(repo_err)?
            else {
                return Err(Fail::Skip);
            };
            let status = ConsultationStatus::parse(&locked.status)
                .ok_or(OrderingError::Internal("order_status"))?;
            if !matches!(
                status,
                ConsultationStatus::Confirmed | ConsultationStatus::InProgress
            ) {
                return Err(Fail::Skip);
            }
            // Jam sesudah kunci pesanan (pola masuk ruang sesi).
            let now = tx_clock.now();
            let session = consultation::session_of_order(&mut *conn, order_id)
                .await
                .map_err(db)?
                .ok_or(OrderingError::Internal("session_missing"))?;
            if now < session.scheduled_start_at {
                return Err(Fail::Skip);
            }
            let attendance = consultation::attendance_of(&mut *conn, session.id)
                .await
                .map_err(db)?;
            let funds = payment::captured_funds_in_tx(&mut *conn, order_id)
                .await
                .map_err(refund_error)?
                .ok_or(OrderingError::Internal("confirmed_without_capture"))?;
            let facts = attendance_facts(
                &mut *conn,
                order_id,
                &session,
                attendance,
                funds.order_price_lock_id,
            )
            .await?;
            // Ketidakhadiran (bergabung pertama tidak sebelum batas pihak itu) dinilai lebih dulu; "Selesai" hanya bila
            // kedua pihak hadir dan durasi habis.
            let ending = match no_show_verdict(&facts, now) {
                Some(verdict) => Ending::NoShow(verdict),
                None if session_completion_due(&facts, now) => Ending::Completed,
                None => return Err(Fail::Skip),
            };
            let (reason, action) = match ending {
                Ending::NoShow(NoShow::HealthWorker) => {
                    (REASON_HEALTH_WORKER_NO_SHOW, HEALTH_WORKER_NO_SHOW_ACTION)
                }
                Ending::NoShow(NoShow::Patient) => (REASON_PATIENT_NO_SHOW, PATIENT_NO_SHOW_ACTION),
                Ending::Completed => (REASON_SESSION_COMPLETED, COMPLETED_ACTION),
            };
            let mut store = OrderStatusStore {
                conn: &mut *conn,
                order_id,
                order_kind: CONSULTATION_KIND,
                event_id: new_id(),
                actor_account_id: None,
                actor_partner_id: None,
                reason_code: Some(reason),
                correlation_id,
                at: now,
            };
            let step = match ending {
                Ending::NoShow(NoShow::HealthWorker) => {
                    status_flow::transition(
                        &mut store,
                        &SystemMarksHealthWorkerNoShow,
                        ConsultationStatus::HealthWorkerNoShow,
                    )
                    .await
                }
                Ending::NoShow(NoShow::Patient) => {
                    status_flow::transition(
                        &mut store,
                        &SystemMarksPatientNoShow,
                        ConsultationStatus::PatientNoShow,
                    )
                    .await
                }
                Ending::Completed => {
                    status_flow::transition(
                        &mut store,
                        &SystemCompletesSession,
                        ConsultationStatus::Completed,
                    )
                    .await
                }
            }
            .map_err(|e| match e {
                // Kehadiran dan status tidak cocok (misalnya kedua pihak tercatat hadir pada pesanan yang masih
                // "Terkonfirmasi"): data perlu diperiksa, tanpa efek.
                status_flow::TransitionError::NotAllowed { .. } => {
                    tracing::error!(patient_order_id = %order_id, "consultation_no_show_status_mismatch");
                    Fail::Skip
                }
                other => Fail::Order(transition_error::<ConsultationStatus>(other)),
            })?;
            consultation::write_session_retention_anchors_in_tx(&mut *conn, &session, now, None)
                .await
                .map_err(db)?;
            let mut events = vec![
                status_event(
                    action,
                    &context,
                    order_id,
                    locked.care_recipient_id,
                    locked.partner_id,
                    step.version,
                    step.from,
                    step.to,
                )
                .map_err(|_| OrderingError::Internal("audit_event"))?,
            ];
            let outcome = match ending {
                Ending::NoShow(NoShow::HealthWorker) => {
                    let refund = refund_whole_payment(
                        &mut *conn,
                        order_id,
                        locked.partner_id,
                        funds,
                        correlation_id,
                        &context,
                        now,
                    )
                    .await?;
                    let refund_created = refund.is_some();
                    events.extend(refund.unwrap_or_default());
                    NoShowOutcome::HealthWorkerNoShow { refund_created }
                }
                Ending::NoShow(NoShow::Patient) => {
                    notify_patient_no_show(&mut *conn, locked.patient_id, order_id, now).await?;
                    NoShowOutcome::PatientNoShow
                }
                Ending::Completed => NoShowOutcome::Completed,
            };
            Ok((outcome, events))
        })
    })
    .await;
    match result {
        Ok(outcome) => {
            tracing::info!(
                patient_order_id = %order_id,
                status = match outcome {
                    NoShowOutcome::HealthWorkerNoShow { .. } => "health_worker_no_show",
                    NoShowOutcome::PatientNoShow => "patient_no_show",
                    NoShowOutcome::Completed => "completed",
                    NoShowOutcome::Untouched => "untouched",
                },
                refund = matches!(outcome, NoShowOutcome::HealthWorkerNoShow { refund_created: true }),
                "consultation_no_show_closed"
            );
            Ok(outcome)
        }
        Err(AuditedTxError::Work(Fail::Skip)) => Ok(NoShowOutcome::Untouched),
        Err(AuditedTxError::Work(Fail::Order(e))) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(OrderingError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(OrderingError::Database),
    }
}

// ---------------------------------------------------------------- pekerja

/// Pengaturan pekerja (angka teknis, bukan parameter bisnis).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoShowSweepSettings {
    /// Jeda antar-putaran. Status ketidakhadiran dapat terlambat paling lama selama jeda ini sesudah batas habis.
    pub interval: Duration,
    /// Pesanan per halaman pemindaian.
    pub batch: i64,
    /// Halaman paling banyak per putaran (menjaga satu putaran tetap pendek).
    pub max_pages: usize,
}

impl NoShowSweepSettings {
    /// Satu putaran per 30 detik, 200 pesanan per halaman, paling banyak 50 halaman.
    pub const DEFAULT: Self = Self {
        interval: Duration::from_secs(30),
        batch: 200,
        max_pages: 50,
    };
}

/// Hasil satu putaran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NoShowSweepReport {
    /// Menjadi "Tenaga kesehatan tidak hadir".
    pub health_worker_no_show: usize,
    /// Menjadi "Pasien tidak hadir".
    pub patient_no_show: usize,
    /// Menjadi "Selesai".
    pub completed: usize,
    /// Dinilai tanpa efek.
    pub untouched: usize,
    /// PB-02/PB-03 tidak ada di snapshot (gagal-tertutup).
    pub unavailable: usize,
    /// Gagal (dicoba lagi putaran berikutnya).
    pub failed: usize,
}

/// Pesanan konsultasi calon penilaian pada `now` (status terbuka dan sesi sudah mulai), satu halaman sesudah
/// ID `after` (`None` = awal). Mengembalikan calon dan ID terakhir halaman (`None` = halaman habis). Baca-saja.
pub async fn consultation_no_show_candidates(
    pool: &PgPool,
    now: OffsetDateTime,
    after: Option<Uuid>,
    batch: i64,
) -> Result<(Vec<Uuid>, Option<Uuid>), OrderingError> {
    let batch = batch.max(1);
    let page = crepo::open_consultation_orders(pool, after, batch)
        .await
        .map_err(|e| match e {
            RepoError::Unavailable => OrderingError::Database,
            _ => OrderingError::Internal("no_show_candidates"),
        })?;
    let full = i64::try_from(page.len()).unwrap_or(i64::MAX) >= batch;
    let last = page.last().copied().filter(|_| full);
    let mut conn = pool.acquire().await.map_err(db)?;
    let due = consultation::started_sessions(&mut conn, &page, now)
        .await
        .map_err(db)?;
    Ok((due, last))
}

/// Posisi pemindaian antar-putaran (di memori proses worker; tiap instans punya posisinya sendiri, aman karena setiap
/// pesanan dinilai di bawah kunci). Putaran berikutnya melanjutkan dari halaman terakhir putaran sebelumnya dan kembali
/// ke awal sesudah halaman habis, sehingga setiap pesanan terbuka dinilai paling lambat sekali per
/// `ceil(pesanan terbuka / (batch × max_pages))` putaran, berapa pun jumlah pesanan terkonfirmasi yang belum mulai.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoShowSweepCursor {
    after: Option<Uuid>,
}

impl NoShowSweepReport {
    fn absorb(&mut self, other: Self) {
        self.health_worker_no_show += other.health_worker_no_show;
        self.patient_no_show += other.patient_no_show;
        self.completed += other.completed;
        self.untouched += other.untouched;
        self.unavailable += other.unavailable;
        self.failed += other.failed;
    }
}

/// Menjalankan paling banyak `max_pages` halaman mulai dari `cursor`. `page(after)` memproses satu halaman dan
/// mengembalikan ID terakhirnya (`None` = halaman habis, putaran berikutnya mulai dari awal). Galat menghentikan putaran
/// dan kursor tetap di halaman terakhir yang berhasil.
async fn walk_pages<F, Fut>(
    cursor: &mut NoShowSweepCursor,
    max_pages: usize,
    mut page: F,
) -> Result<NoShowSweepReport, OrderingError>
where
    F: FnMut(Option<Uuid>) -> Fut,
    Fut: std::future::Future<Output = Result<(NoShowSweepReport, Option<Uuid>), OrderingError>>,
{
    let mut report = NoShowSweepReport::default();
    for _ in 0..max_pages.max(1) {
        let (part, last) = page(cursor.after).await?;
        report.absorb(part);
        cursor.after = last;
        if last.is_none() {
            break;
        }
    }
    Ok(report)
}

/// Satu halaman calon sesudah `after` pada jam `clock`: setiap calon dinilai ([`close_consultation_no_show`]).
async fn sweep_page(
    pool: &PgPool,
    clock: &Arc<dyn Clock>,
    after: Option<Uuid>,
    batch: i64,
) -> Result<(NoShowSweepReport, Option<Uuid>), OrderingError> {
    let mut report = NoShowSweepReport::default();
    let (due, last) = consultation_no_show_candidates(pool, clock.now(), after, batch).await?;
    for id in due {
        match close_consultation_no_show(pool, Arc::clone(clock), id).await {
            Ok(NoShowOutcome::HealthWorkerNoShow { .. }) => report.health_worker_no_show += 1,
            Ok(NoShowOutcome::PatientNoShow) => report.patient_no_show += 1,
            Ok(NoShowOutcome::Completed) => report.completed += 1,
            Ok(NoShowOutcome::Untouched) => report.untouched += 1,
            Err(OrderingError::Unavailable) => report.unavailable += 1,
            Err(e) => {
                tracing::warn!(patient_order_id = %id, error = %e, "consultation_no_show_order_failed");
                report.failed += 1;
            }
        }
    }
    Ok((report, last))
}

/// Satu putaran pada jam `clock` mulai dari `cursor` (lihat dokumentasi modul dan [`NoShowSweepCursor`]). Galat hanya
/// untuk kegagalan membaca calon; kegagalan satu pesanan dicatat di laporan dan dicoba lagi putaran berikutnya.
pub async fn sweep_consultation_no_shows(
    pool: &PgPool,
    clock: &Arc<dyn Clock>,
    settings: NoShowSweepSettings,
    cursor: &mut NoShowSweepCursor,
) -> Result<NoShowSweepReport, OrderingError> {
    walk_pages(cursor, settings.max_pages, |after| {
        sweep_page(pool, clock, after, settings.batch)
    })
    .await
}

/// Perulangan pekerja sampai proses berhenti; galat putaran hanya dicatat.
pub async fn run_consultation_no_shows(
    pool: PgPool,
    clock: Arc<dyn Clock>,
    settings: NoShowSweepSettings,
) {
    let mut cursor = NoShowSweepCursor::default();
    loop {
        match sweep_consultation_no_shows(&pool, &clock, settings, &mut cursor).await {
            // Pesanan yang batasnya belum habis dinilai tanpa efek di setiap putaran; hanya perubahan dan galat dicatat.
            Ok(r)
                if r.health_worker_no_show
                    + r.patient_no_show
                    + r.completed
                    + r.unavailable
                    + r.failed
                    > 0 =>
            {
                tracing::info!(
                    health_worker_no_show = r.health_worker_no_show,
                    patient_no_show = r.patient_no_show,
                    completed = r.completed,
                    untouched = r.untouched,
                    unavailable = r.unavailable,
                    failed = r.failed,
                    "consultation_no_show_round"
                );
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "consultation_no_show_round_failed"),
        }
        tokio::time::sleep(settings.interval).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Halaman `batch` ID sesudah `after` dari daftar terurut `ids` (pola `open_consultation_orders` +
    /// `consultation_no_show_candidates`: ID terakhir hanya bila halaman penuh).
    fn page_of(ids: &[Uuid], after: Option<Uuid>, batch: usize) -> (Vec<Uuid>, Option<Uuid>) {
        let page: Vec<Uuid> = ids
            .iter()
            .copied()
            .filter(|id| after.is_none_or(|a| *id > a))
            .take(batch)
            .collect();
        let last = (page.len() >= batch)
            .then(|| page.last().copied())
            .flatten();
        (page, last)
    }

    // trace: US-307 AC1–AC3 (setiap pesanan terbuka akhirnya dinilai; review kode M2aj non-blokir: pindaian yang selalu
    // mulai dari awal dengan batas halaman tidak pernah mencapai pesanan di belakang). NEG: tanpa kursor, putaran
    // berikutnya mengulang halaman yang sama; galat halaman tidak memajukan kursor
    #[tokio::test]
    async fn the_cursor_reaches_every_order_across_rounds_and_wraps_around() {
        let mut ids: Vec<Uuid> = (0..10).map(|_| new_id()).collect();
        ids.sort();
        let (batch, max_pages) = (3, 1);
        let mut cursor = NoShowSweepCursor::default();
        let mut seen = Vec::new();
        for _ in 0..4 {
            let seen_ref = &mut seen;
            let ids_ref = &ids;
            let report = walk_pages(&mut cursor, max_pages, |after| {
                let (page, last) = page_of(ids_ref, after, batch);
                seen_ref.extend(page.iter().copied());
                let report = NoShowSweepReport {
                    untouched: page.len(),
                    ..NoShowSweepReport::default()
                };
                async move { Ok((report, last)) }
            })
            .await
            .unwrap();
            assert!(report.untouched <= batch);
        }
        // Empat putaran satu halaman = 3 + 3 + 3 + 1: semua pesanan dinilai tepat sekali, lalu kembali ke awal.
        assert_eq!(seen, ids);
        assert_eq!(cursor, NoShowSweepCursor::default());
        let mut again = Vec::new();
        walk_pages(&mut cursor, max_pages, |after| {
            let (page, last) = page_of(&ids, after, batch);
            again.extend(page.iter().copied());
            async move { Ok((NoShowSweepReport::default(), last)) }
        })
        .await
        .unwrap();
        assert_eq!(again, ids[..3]);

        // Halaman gagal: kursor tetap, putaran berikutnya mengulang halaman itu.
        let before = cursor;
        let failed = walk_pages(&mut cursor, max_pages, |_| async {
            Err::<(NoShowSweepReport, Option<Uuid>), _>(OrderingError::Database)
        })
        .await;
        assert!(matches!(failed, Err(OrderingError::Database)));
        assert_eq!(cursor, before);

        // Banyak halaman dalam satu putaran: berhenti begitu halaman habis (tanpa halaman kosong berulang).
        let mut cursor = NoShowSweepCursor::default();
        let mut calls = 0;
        let report = walk_pages(&mut cursor, 50, |after| {
            calls += 1;
            let (page, last) = page_of(&ids, after, batch);
            let report = NoShowSweepReport {
                untouched: page.len(),
                ..NoShowSweepReport::default()
            };
            async move { Ok((report, last)) }
        })
        .await
        .unwrap();
        assert_eq!((report.untouched, calls), (10, 4));
        assert_eq!(cursor, NoShowSweepCursor::default());
    }
}
