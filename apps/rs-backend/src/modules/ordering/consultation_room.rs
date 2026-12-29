//! Pasien membuka ruang sesi konsultasi (US-305 AC1, US-306 AC1, bagian aplikasi pasien; PRD §3.5; ADR-016 butir 3;
//! ADR-038 butir 2). `POST /patient/v1/consultation-bookings/{order_id}/room-entries`.
//!
//! Aturan (pesanan milik akun pemanggil; akun lain = `3001` + E-05 hasil gagal, pola `foreign_order`):
//! - hanya "Terkonfirmasi" atau "Berlangsung" (lainnya `3005`), sejak tepat waktu mulai (`3239` sebelumnya) sampai sebelum
//!   akhir jadwal (`3240` sesudahnya; sesi tidak diperpanjang, US-305 AC4/US-306 AC3). Jam = jam server aplikasi yang
//!   dibaca sesudah pesanan dikunci;
//! - waktu bergabung pertama pasien dicatat server di `consultation_attendance_event` lewat `consultation::api`; membuka
//!   ulang ruang tidak menambah baris dan tidak menggeser waktu bergabung pertama (kiriman ulang aman, KU-05);
//! - pihak pertama yang bergabung memindahkan pesanan "Terkonfirmasi → Berlangsung" oleh sistem (alasan
//!   `participant_joined`, E-09) di transaksi yang sama dengan pencatatan kehadirannya.
//!
//! Dua jalur karena `in_audited_tx` wajib menulis minimal satu event: (1) transaksi biasa untuk sesi yang sudah
//! "Berlangsung" (hanya kehadiran, tanpa aksi teraudit); (2) bila pesanan masih "Terkonfirmasi", transaksi beraudit yang
//! mengunci ulang dan menilai ulang. Status hanya maju (Terkonfirmasi → Berlangsung → status akhir), sehingga perpindahan
//! antarjalur paling banyak dua kali.
//!
//! Belum di sini: bergabung tenaga kesehatan (aplikasi tenaga kesehatan, kontrak `nakes`), keluar ruang (`left`), isi
//! chat (EN-19 proses `realtime`) dan token ruang video (LiveKit), serta batas ketidakhadiran PB-02/PB-03 (US-307).

use super::cancel_paid::transition_error;
use super::consultation_domain::{
    CONSULTATION_KIND, ConsultationStatus, RoomEntry, RoomRefusal, SystemStartsSession, room_entry,
};
use super::consultation_repo as crepo;
use super::consultation_service::{ConsultationCtx, patient_of};
use super::error::OrderingError;
use super::foreign_order::{OrderFamily, reported_if_foreign};
use super::payment_link::status_event;
use super::repo::OrderStatusStore;
use super::service::{client_ip, repo_err};
use crate::modules::consultation::api::{self as consultation, Attendance, Participant, Session};
use audit::{AuditContext, AuditedTxError, Source, SourceComponent, in_audited_tx};
use authz::Principal;
use foundation::{Clock, Uuid, new_id};
use sqlx::PgConnection;
use std::sync::Arc;
use time::OffsetDateTime;

/// Pola rute (log dan catatan penolakan; bukan URL berisi ID).
const ROUTE_ROOM_ENTRY: &str = "/patient/v1/consultation-bookings/{order_id}/room-entries";

/// Kode alasan event status "Berlangsung" (`order_status_event.reason_code`).
const REASON_PARTICIPANT_JOINED: &str = "participant_joined";

/// Ruang sesi yang dibuka pasien.
#[derive(Debug, Clone)]
pub(super) struct RoomView {
    pub(super) order_id: Uuid,
    pub(super) status: ConsultationStatus,
    pub(super) consultation_mode: String,
    pub(super) scheduled_start_at: OffsetDateTime,
    pub(super) scheduled_end_at: OffsetDateTime,
    pub(super) attendance: Attendance,
}

fn db<E>(_: E) -> OrderingError {
    OrderingError::Database
}

fn refusal(r: RoomRefusal) -> OrderingError {
    match r {
        RoomRefusal::Status => OrderingError::StatusConflict,
        RoomRefusal::NotOpenYet => OrderingError::RoomNotOpen,
        RoomRefusal::Ended => OrderingError::SessionEnded,
    }
}

fn view(
    order_id: Uuid,
    status: ConsultationStatus,
    s: Session,
    attendance: Attendance,
) -> RoomView {
    RoomView {
        order_id,
        status,
        consultation_mode: s.consultation_mode,
        scheduled_start_at: s.scheduled_start_at,
        scheduled_end_at: s.scheduled_end_at,
        attendance,
    }
}

/// Pesanan konsultasi milik pasien yang sudah dikunci (`FOR UPDATE`, kepemilikan di kueri kunci, TD-1309) beserta
/// sesinya, status, dan jam server sesudah kunci.
struct Locked {
    care_recipient_id: Option<Uuid>,
    partner_id: Uuid,
    status: ConsultationStatus,
    session: Session,
    now: OffsetDateTime,
}

async fn lock(
    conn: &mut PgConnection,
    clock: &dyn Clock,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<Locked, OrderingError> {
    let row = crepo::lock_own_consultation(&mut *conn, patient_id, order_id)
        .await
        .map_err(repo_err)?
        .ok_or(OrderingError::NotFound)?;
    let status =
        ConsultationStatus::parse(&row.status).ok_or(OrderingError::Internal("order_status"))?;
    let session = consultation::session_of_order(&mut *conn, order_id)
        .await
        .map_err(db)?
        .ok_or(OrderingError::Internal("session_missing"))?;
    Ok(Locked {
        care_recipient_id: row.care_recipient_id,
        partner_id: row.partner_id,
        status,
        session,
        now: clock.now(),
    })
}

/// Membuka ruang sesi pesanan konsultasi `order_id` milik pemanggil (lihat dokumentasi modul).
pub(super) async fn enter(
    ctx: &ConsultationCtx<'_>,
    principal: &Principal,
    order_id: Uuid,
) -> Result<RoomView, OrderingError> {
    let patient_id = patient_of(ctx, principal).await?;
    reported_if_foreign(
        enter_own(ctx, principal, patient_id, order_id).await,
        ctx.pool,
        principal,
        ROUTE_ROOM_ENTRY,
        patient_id,
        order_id,
        OrderFamily::Consultation,
    )
    .await
}

async fn enter_own(
    ctx: &ConsultationCtx<'_>,
    principal: &Principal,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<RoomView, OrderingError> {
    // Jalur 1 → (Terkonfirmasi) jalur 2 → (sudah Berlangsung karena pihak lain lebih dulu) jalur 1 lagi.
    if let Some(v) = join_running(ctx, principal, patient_id, order_id).await? {
        return Ok(v);
    }
    if let Some(v) = start_session(ctx, principal, patient_id, order_id).await? {
        return Ok(v);
    }
    join_running(ctx, principal, patient_id, order_id)
        .await?
        .ok_or(OrderingError::StatusConflict)
}

/// Jalur 1: sesi "Berlangsung" = catat kehadiran pasien (bila belum) di transaksi biasa. `Ok(None)` = pesanan masih
/// "Terkonfirmasi" di dalam jendela waktu (perlu jalur 2); transaksi dibatalkan tanpa efek.
async fn join_running(
    ctx: &ConsultationCtx<'_>,
    principal: &Principal,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<Option<RoomView>, OrderingError> {
    let mut tx = ctx.pool.begin().await.map_err(db)?;
    let l = lock(&mut tx, ctx.clock, patient_id, order_id).await?;
    let start = l.session.scheduled_start_at;
    match room_entry(l.status, l.now, start, l.session.scheduled_end_at).map_err(refusal)? {
        RoomEntry::StartSession => {
            tx.rollback().await.map_err(db)?;
            return Ok(None);
        }
        RoomEntry::Join => {}
    }
    let attendance = consultation::record_first_join_in_tx(
        &mut tx,
        l.session.id,
        Participant::Patient,
        principal.account_id(),
        l.now,
    )
    .await
    .map_err(db)?;
    tx.commit().await.map_err(db)?;
    Ok(Some(view(order_id, l.status, l.session, attendance)))
}

/// Galat di dalam transaksi beraudit.
enum Fail {
    /// Sudah "Berlangsung" (pihak lain bergabung lebih dulu): kembali ke jalur 1 tanpa efek.
    AlreadyRunning,
    Order(OrderingError),
}

impl From<OrderingError> for Fail {
    fn from(e: OrderingError) -> Self {
        Self::Order(e)
    }
}

/// Jalur 2: pasien pihak pertama yang bergabung = "Terkonfirmasi → Berlangsung" oleh sistem (E-09) dan kehadirannya
/// dicatat di transaksi beraudit yang sama. `Ok(None)` = sudah "Berlangsung" saat dikunci ulang.
async fn start_session(
    ctx: &ConsultationCtx<'_>,
    principal: &Principal,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<Option<RoomView>, OrderingError> {
    let context = AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::PatientApp).ip(client_ip(principal)?),
    );
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    let clock: Arc<dyn Clock> = Arc::clone(&ctx.shared_clock);
    let result = in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            let l = lock(&mut *conn, clock.as_ref(), patient_id, order_id).await?;
            let start = l.session.scheduled_start_at;
            match room_entry(l.status, l.now, start, l.session.scheduled_end_at).map_err(refusal)? {
                RoomEntry::Join => return Err(Fail::AlreadyRunning),
                RoomEntry::StartSession => {}
            }
            let mut store = OrderStatusStore {
                conn: &mut *conn,
                order_id,
                order_kind: CONSULTATION_KIND,
                event_id: new_id(),
                actor_account_id: None,
                actor_partner_id: None,
                reason_code: Some(REASON_PARTICIPANT_JOINED),
                correlation_id,
                at: l.now,
            };
            let step = status_flow::transition(
                &mut store,
                &SystemStartsSession,
                ConsultationStatus::InProgress,
            )
            .await
            .map_err(transition_error)?;
            let attendance = consultation::record_first_join_in_tx(
                &mut *conn,
                l.session.id,
                Participant::Patient,
                account_id,
                l.now,
            )
            .await
            .map_err(db)?;
            let event = status_event(
                "patient_order_started",
                &context,
                order_id,
                l.care_recipient_id,
                l.partner_id,
                step.version,
                step.from,
                step.to,
            )
            .map_err(|_| OrderingError::Internal("audit_event"))?;
            Ok((view(order_id, step.to, l.session, attendance), vec![event]))
        })
    })
    .await;
    match result {
        Ok(v) => {
            tracing::info!(patient_order_id = %order_id, "consultation_session_started");
            Ok(Some(v))
        }
        Err(AuditedTxError::Work(Fail::AlreadyRunning)) => Ok(None),
        Err(AuditedTxError::Work(Fail::Order(e))) => Err(e),
        Err(AuditedTxError::Database { sqlstate }) => Err(match sqlstate.as_deref() {
            Some("40001" | "40P01") => OrderingError::StatusConflict,
            _ => OrderingError::Database,
        }),
        Err(AuditedTxError::Audit(_)) => Err(OrderingError::Internal("audit")),
    }
}
