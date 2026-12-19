//! Pengingat jadwal (US-1002; BR-050, PB-08, matriks EP-10 "Pengingat jadwal (PB-08)": email dan di dalam aplikasi).
//!
//! Pekerja (`rs-backend worker`) menyapu pesanan terjadwal "Terkonfirmasi" secara berkala. Saat ini hanya pendaftaran
//! klinik dan lab yang punya jadwal (`appointment`); konsultasi (US-304) dan home visit memakai jalur ini saat modulnya
//! dibangun. Urutan satu putaran:
//! 1. Baca PB-08 lingkup `reminder_1` dan `reminder_2` yang berlaku sekarang (`platform::api::business_parameter_at`).
//!    Salah satu tidak ada atau satuannya tidak dikenal = putaran gagal-tertutup tanpa pengingat (tidak memakai angka
//!    bawaan).
//! 2. Ambil kandidat: jadwal belum mulai, status "Terkonfirmasi", dan ada lingkup yang waktunya tiba, tidak lebih awal
//!    dari saat terkonfirmasi, serta belum diputuskan.
//! 3. Per pesanan, satu transaksi: kunci proyeksi status (`FOR UPDATE SKIP LOCKED`; status lain = AC3, tidak
//!    diingatkan), putuskan dengan `domain::plan_reminders`, catat `order_reminder` (ON CONFLICT DO NOTHING), dan hanya
//!    bila baris `sent` benar-benar tersisip panggil `notification::api::notify_patient` di transaksi yang sama. Dengan
//!    demikian pengingat tidak pernah terkirim dua kali walau beberapa instans worker berjalan (ADR-007).
//!
//! Bukan aksi sensitif (PRD US-1002 "Audit: tidak ada aksi sensitif"): tanpa event audit, transaksi biasa. Isi
//! notifikasi hanya kode kejadian dan ID pesanan (AB-73). Waktu dari `Clock` (KEPUTUSAN-131); batas waktu absolut
//! (AB-43).

use super::domain::{ReminderSlot, plan_reminders};
use super::error::OrderingError;
use super::repo::{self, NewReminder, RepoError};
use super::service::parameter_duration;
use crate::modules::notification::api::{NotificationEvent, notify_patient};
use crate::modules::platform::api::{self as platform, ParameterKey};
use crate::modules::profile::api as profile;
use foundation::{Clock, FixedClock, Uuid, new_id};
use sqlx::PgPool;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

/// Lingkup PB-08 (DD A6.3, CHECK `ck_order_reminder_reminder_key`).
const REMINDER_SCOPES: [&str; 2] = ["reminder_1", "reminder_2"];

/// Pengaturan pekerja pengingat (angka teknis, bukan parameter bisnis).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReminderSettings {
    /// Jeda antar-putaran. Pengingat dapat terlambat paling lama selama jeda ini.
    pub interval: Duration,
    /// Pesanan paling banyak per putaran; sisanya diambil putaran berikutnya (jadwal terdekat dulu).
    pub batch: i64,
}

impl ReminderSettings {
    /// Satu putaran per menit, 200 pesanan per putaran.
    pub const DEFAULT: Self = Self {
        interval: Duration::from_secs(60),
        batch: 200,
    };
}

/// Hasil satu putaran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReminderReport {
    /// Pengingat yang dikirim (notifikasi dijadwalkan).
    pub sent: usize,
    /// Lingkup yang dilewati karena pengingat lain yang lebih dekat ke jadwal dikirim bersamaan, atau pemilik pesanan
    /// tidak lagi punya akun.
    pub skipped: usize,
    /// Pesanan yang gagal diproses (dicoba lagi putaran berikutnya).
    pub failed: usize,
}

/// Galat sqlx langsung (acquire, begin, commit) menjadi [`OrderingError::Database`] setelah jenisnya dicatat (TD-775):
/// tahap, jenis varian, dan SQLSTATE saja, tanpa teks galat.
fn db_err(stage: &'static str) -> impl FnOnce(sqlx::Error) -> OrderingError {
    move |e| {
        tracing::warn!(
            stage,
            kind = repo::db_error_kind(&e),
            sqlstate = %repo::db_sqlstate(&e),
            "appointment_reminder_db_failed"
        );
        OrderingError::Database
    }
}

fn repo_err(e: RepoError) -> OrderingError {
    match e {
        RepoError::Unavailable => OrderingError::Database,
        RepoError::Corrupt => OrderingError::Internal("reminder_row"),
        RepoError::RequestTaken | RepoError::Other => OrderingError::Internal("reminder_write"),
    }
}

/// Nilai PB-08 yang berlaku pada `now` untuk setiap lingkup. `Unavailable` bila salah satu belum ada.
async fn reminder_slots(
    pool: &PgPool,
    now: OffsetDateTime,
) -> Result<Vec<ReminderSlot>, OrderingError> {
    let mut conn = pool.acquire().await.map_err(db_err("pb_08_acquire"))?;
    let mut slots = Vec::with_capacity(REMINDER_SCOPES.len());
    for scope in REMINDER_SCOPES {
        let key = ParameterKey::new("pb_08", scope).ok_or(OrderingError::Internal("pb_08_key"))?;
        let value = platform::business_parameter_at(&mut conn, key, now)
            .await
            .map_err(|e| {
                // Teks galat parameter hanya pesan tetap (tanpa nilai), lihat `ParameterError`.
                tracing::warn!(scope, error = %e, "appointment_reminder_pb_08_read_failed");
                OrderingError::Database
            })?
            .ok_or_else(|| {
                tracing::error!(scope, "pb_08_missing");
                OrderingError::Unavailable
            })?;
        let lead =
            parameter_duration(value.value, value.unit).ok_or(OrderingError::Internal("pb_08"))?;
        slots.push(ReminderSlot {
            key: scope,
            lead,
            parameter_id: value.id,
        });
    }
    Ok(slots)
}

/// Keputusan untuk satu pesanan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct OrderOutcome {
    sent: usize,
    skipped: usize,
}

async fn decide_order(
    pool: &PgPool,
    now: OffsetDateTime,
    slots: &[ReminderSlot],
    order_id: Uuid,
) -> Result<OrderOutcome, OrderingError> {
    let mut tx = pool.begin().await.map_err(db_err("order_begin"))?;
    let Some(target) = repo::lock_reminder_target(&mut tx, order_id)
        .await
        .map_err(repo_err)?
    else {
        // Tidak lagi "Terkonfirmasi" (AC3) atau sedang dikunci transaksi lain.
        return Ok(OrderOutcome::default());
    };
    let recorded = repo::recorded_reminders(&mut tx, order_id)
        .await
        .map_err(repo_err)?;
    let plan = plan_reminders(
        target.scheduled_start_at,
        target.confirmed_at,
        now,
        slots,
        &recorded,
    );
    if plan.is_empty() {
        return Ok(OrderOutcome::default());
    }
    let account_id = profile::account_id_of_patient(&mut tx, target.patient_id)
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, "appointment_reminder_owner_read_failed");
            OrderingError::Database
        })?;
    let mut outcome = OrderOutcome::default();
    for d in plan {
        // Pemilik pesanan tanpa akun (dihapus/dianonimkan): lingkup dicatat dilewati supaya tidak dicoba terus.
        let send = d.send && account_id.is_some();
        let inserted = repo::insert_reminder(
            &mut tx,
            &NewReminder {
                id: new_id(),
                created_at: now,
                order_id,
                reminder_key: d.slot.key,
                sent: send,
                due_at: d.due_at,
                parameter_id: d.slot.parameter_id,
            },
        )
        .await
        .map_err(repo_err)?;
        if !inserted {
            continue;
        }
        match (send, account_id) {
            (true, Some(account)) => {
                notify_patient(
                    &mut tx,
                    NotificationEvent::AppointmentReminder,
                    account,
                    order_id,
                    &FixedClock::new(now),
                )
                .await
                .map_err(|_| OrderingError::Internal("reminder_notify"))?;
                outcome.sent += 1;
            }
            _ => outcome.skipped += 1,
        }
    }
    tx.commit().await.map_err(db_err("order_commit"))?;
    Ok(outcome)
}

/// Satu putaran pengingat jadwal (US-1002) pada jam `clock`, paling banyak `batch` pesanan. Galat hanya untuk
/// kegagalan sebelum pesanan diproses (PB-08 tidak ada, database tidak tersedia); kegagalan satu pesanan dicatat di
/// [`ReminderReport::failed`] dan dicoba lagi putaran berikutnya.
pub async fn sweep_appointment_reminders(
    pool: &PgPool,
    clock: &dyn Clock,
    batch: i64,
) -> Result<ReminderReport, OrderingError> {
    let now = clock.now();
    let slots = reminder_slots(pool, now).await?;
    let longest = slots
        .iter()
        .map(|s| s.lead)
        .max()
        .ok_or(OrderingError::Internal("pb_08_empty"))?;
    let horizon = now
        .checked_add(longest)
        .ok_or(OrderingError::Internal("pb_08_horizon"))?;
    let keys: Vec<String> = slots.iter().map(|s| s.key.to_string()).collect();
    let leads: Vec<i64> = slots.iter().map(|s| s.lead.whole_seconds()).collect();
    let candidates = repo::reminder_candidates(pool, now, horizon, &keys, &leads, batch.max(1))
        .await
        .map_err(repo_err)?;
    let mut report = ReminderReport::default();
    for order_id in candidates {
        match decide_order(pool, now, &slots, order_id).await {
            Ok(o) => {
                report.sent += o.sent;
                report.skipped += o.skipped;
            }
            Err(e) => {
                tracing::warn!(error = %e, "appointment_reminder_order_failed");
                report.failed += 1;
            }
        }
    }
    Ok(report)
}

/// Perulangan pekerja pengingat sampai proses berhenti; galat putaran hanya dicatat.
pub async fn run_appointment_reminders(
    pool: PgPool,
    clock: Arc<dyn Clock>,
    settings: ReminderSettings,
) {
    loop {
        match sweep_appointment_reminders(&pool, clock.as_ref(), settings.batch).await {
            Ok(r) if r.sent > 0 || r.skipped > 0 || r.failed > 0 => {
                tracing::info!(
                    sent = r.sent,
                    skipped = r.skipped,
                    failed = r.failed,
                    "appointment_reminder_round"
                );
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "appointment_reminder_round_failed"),
        }
        tokio::time::sleep(settings.interval).await;
    }
}
