//! Use case pemesanan sesi konsultasi pasien (US-304 AC1, AC3; ADR-038 butir 3.3, 5, 6, 12, 13). Modul kritis T1 (harga,
//! penahanan slot milik Ruang Sehat, kunci data).
//!
//! Urutan `create` (ADR-038 butir 3.3; KEPUTUSAN-125: tidak ada panggilan OpenBao selama transaksi terbuka):
//! 1. sakelar `CONSULTATION_BOOKING_ENABLED` (mati = `3213`) dan batas laju per akun (`1006`) diperiksa handler lewat
//!    [`admit`] sebelum badan divalidasi;
//! 2. replay idempoten per akun pemanggil dan jenis `consultation` (KEPUTUSAN-2290): isian sama = pesanan yang ada,
//!    berbeda (termasuk keluhan, dibandingkan di memori; DEK musnah) = `3006`;
//! 3. gerbang persetujuan (`3220`–`3222`) dan US-107 (`3207`);
//! 4. pemeriksaan baca-saja yang murah: slot dan jenis (`3208`), tenaga kesehatan siap melayani (`3208`), PPN profesi
//!    (`3213`), harga (`3213` tidak tersedia, `3209` berubah), PB-01/02/03/07 (`9003`), batas bayar ≥ `M` (`3208`),
//!    jeda (`1006`) dan batas pesanan menunggu bayar (`3226`);
//! 5. dua DEK (`consultation_chat`, `consultation_clinical`) dibuat lewat keyring;
//! 6. satu transaksi beraudit dengan urutan kunci butir 3.2: advisory 1501 (gerbang persetujuan `_in_tx`) → US-107 →
//!    batas (penentu) → `health_worker FOR SHARE` → slot `FOR UPDATE` → jam dibaca ulang (TD-1311) → batas bayar dan
//!    sisa waktu `M` dihitung ulang → pengambilalihan penahanan → tulis.
//!
//! Keluhan awal tidak pernah ke log, audit, atau galat; respons hanya memuat `has_chief_complaint`.

use super::consultation_domain::{
    self as cdomain, BookingWindows, CONSULTATION_KIND, ConsultationRequest, ConsultationStatus,
    EndingKind, HoldWindow, PatientConsultation,
};
use super::consultation_limits::{
    ConsultationBooking, ConsultationBookingLimits, ROUTE_BOOKING, RateDecision,
};
use super::consultation_payment::expire_unpaid_consultation_in_tx;
use super::consultation_repo::{self as crepo, NewConsultationQuote};
use super::domain::{self, NUMBER_ATTEMPTS, OrderStatus};
use super::error::OrderingError;
use super::foreign_order::{OrderFamily, reported_if_foreign};
use super::payment_link::SystemTransitionError;
use super::repo::{self, NewOrder, RepoError};
use super::service::{
    PATIENT_ORDER_POLICY, actor, audit_value, catalog_err, client_ip, consent_gate,
    owned_recipient, parameter_duration, privacy_err, profile_err, random, repo_err,
};
use crate::modules::catalog::api::{self as catalog, MarginSource, MarginTerms, TaxTreatment};
use crate::modules::consultation::api::{self as consultation, ComplaintComparison, NewSession};
use crate::modules::identity::api as identity;
use crate::modules::payment::api as payment;
use crate::modules::platform::api::{self as platform, ParameterKey};
use crate::modules::practitioner::api::{self as practitioner, BookingSlot, ReadyHealthWorker};
use crate::modules::privacy::api::{self as privacy, DraftPolicy};
use crate::modules::profile::api as profile;
use audit::{
    AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, ObjectRef, Outcome,
    Source, SourceComponent, Subject, in_audited_tx,
};
use authz::{OwnedCareRecipient, Principal, Sensitivity, care_recipient_access};
use crypto::{Container, ContainerType, DataKey, NewDataKey, insert_data_key};
use foundation::{Clock, Uuid, new_id};
use observability::security;
use sqlx::{PgConnection, PgPool};
use status_flow::TransitionError;
use std::sync::Arc;
use time::{Duration, OffsetDateTime};

/// Dependensi use case konsultasi.
pub(super) struct ConsultationCtx<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: &'a dyn Clock,
    /// Jam yang sama dengan `clock`, dapat dipindah ke transaksi beraudit (dibaca ulang sesudah kunci slot, TD-1311).
    pub(super) shared_clock: Arc<dyn Clock>,
    pub(super) drafts: DraftPolicy,
    pub(super) booking: &'a ConsultationBooking,
}

/// Pesanan konsultasi untuk tampilan pasien (tanpa isi keluhan, profesi, atau harga rekanan).
#[derive(Debug, Clone)]
pub(super) struct ConsultationView {
    pub(super) order_id: Uuid,
    pub(super) order_number: String,
    /// Status pesanan konsultasi (termasuk "Berlangsung" dan "Tenaga kesehatan tidak hadir", TD-1781).
    pub(super) status: ConsultationStatus,
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) created_at: OffsetDateTime,
    pub(super) health_worker_id: Uuid,
    pub(super) consultation_slot_id: Uuid,
    pub(super) consultation_mode: String,
    pub(super) scheduled_start_at: OffsetDateTime,
    pub(super) scheduled_end_at: OffsetDateTime,
    pub(super) duration_minutes: i32,
    pub(super) has_chief_complaint: bool,
    pub(super) unit_price_idr: i64,
    /// Batas bayar (penahanan) selama "Menunggu pembayaran".
    pub(super) payment_due_at: Option<OffsetDateTime>,
    /// US-304 AC3: pembatalan sesudah bayar tidak mendapat refund (mulai sesi kurang dari PB-01 lagi). Hanya selama
    /// "Menunggu pembayaran" dan PB-01 berlaku.
    pub(super) non_refundable_cancellation: Option<bool>,
    /// Pasien dapat membatalkan pesanan yang sudah dibayar sekarang (US-805, TD-1604): aturan
    /// [`super::cancel_paid::patient_may_cancel_paid`].
    pub(super) can_cancel_paid: bool,
    /// Refund terbaru pesanan ini (US-806, US-808); `None` bila belum ada.
    pub(super) refund: Option<payment::PatientRefundSummary>,
}

fn db<E>(_: E) -> OrderingError {
    OrderingError::Database
}

/// Instan dipotong ke mikrodetik (presisi `timestamptz`), supaya nilai yang ditulis sama dengan yang dibaca kembali.
fn micros(t: OffsetDateTime) -> Result<OffsetDateTime, OrderingError> {
    t.replace_nanosecond(t.nanosecond() / 1_000 * 1_000)
        .map_err(|_| OrderingError::Internal("clock"))
}

/// Langkah 1: sakelar lalu batas laju per akun (ADR-038 butir 9 dan 13), sebelum validasi badan dan I/O lain.
pub(super) async fn admit(
    ctx: &ConsultationCtx<'_>,
    principal: &Principal,
) -> Result<(), OrderingError> {
    let (true, Some(rate)) = (ctx.booking.enabled, ctx.booking.rate.as_ref()) else {
        return Err(OrderingError::NotBookable);
    };
    match rate.check(principal.account_id()).await {
        RateDecision::Allowed => Ok(()),
        RateDecision::Limited => {
            security::rate_limited(Some(principal.account_id()), ROUTE_BOOKING);
            Err(OrderingError::RateLimited)
        }
    }
}

pub(super) async fn patient_of(
    ctx: &ConsultationCtx<'_>,
    principal: &Principal,
) -> Result<Uuid, OrderingError> {
    profile::patient_id_of_account(ctx.pool, principal.account_id())
        .await
        .map_err(profile_err)?
        .ok_or(OrderingError::NotFound)
}

/// Satu parameter waktu yang berlaku `now` (gagal-tertutup `9003`, tanpa angka bawaan).
async fn window(
    conn: &mut PgConnection,
    code: &'static str,
    scope: &'static str,
    now: OffsetDateTime,
) -> Result<Duration, OrderingError> {
    let key = ParameterKey::new(code, scope).ok_or(OrderingError::Internal("parameter_key"))?;
    let v = platform::business_parameter_at(conn, key, now)
        .await
        .map_err(db)?
        .ok_or_else(|| {
            tracing::error!(parameter = code, "consultation_parameter_missing");
            OrderingError::Unavailable
        })?;
    parameter_duration(v.value, v.unit).ok_or(OrderingError::Internal("parameter_unit"))
}

/// Nilai PB-01 (`consultation`), PB-02, PB-03, PB-07 yang berlaku `now` (ADR-038 butir 3.1).
pub(super) async fn windows_at(
    conn: &mut PgConnection,
    now: OffsetDateTime,
) -> Result<BookingWindows, OrderingError> {
    Ok(BookingWindows {
        pb_02: window(conn, "pb_02", "", now).await?,
        pb_03: window(conn, "pb_03", "", now).await?,
        pb_07: window(conn, "pb_07", "", now).await?,
        pb_01: window(conn, "pb_01", CONSULTATION_KIND, now).await?,
    })
}

/// PB-01 lingkup konsultasi yang berlaku `now` (`None` bila belum ada; tampilan saja).
async fn pb_01_at(
    conn: &mut PgConnection,
    now: OffsetDateTime,
) -> Result<Option<Duration>, OrderingError> {
    let key = ParameterKey::new("pb_01", CONSULTATION_KIND)
        .ok_or(OrderingError::Internal("pb_01_key"))?;
    Ok(platform::business_parameter_at(conn, key, now)
        .await
        .map_err(db)?
        .and_then(|v| parameter_duration(v.value, v.unit)))
}

/// Tenaga kesehatan siap melayani (AB-54) dengan akun aktif; `lock` = `FOR SHARE` (urutan kunci 3.2 langkah 2).
async fn ready_health_worker(
    conn: &mut PgConnection,
    health_worker_id: Uuid,
    lock: bool,
) -> Result<Option<ReadyHealthWorker>, OrderingError> {
    let Some(hw) = practitioner::ready_health_worker(conn, health_worker_id, lock)
        .await
        .map_err(db)?
    else {
        return Ok(None);
    };
    Ok(identity::health_worker_account_active(conn, hw.account_id)
        .await
        .map_err(db)?
        .then_some(hw))
}

/// Slot dapat dipesan untuk isian ini (tanpa melihat penahanan).
fn slot_matches(slot: &BookingSlot, req: &ConsultationRequest) -> bool {
    !slot.deleted
        && slot.booked_order_id.is_none()
        && slot.health_worker_id == req.health_worker_id
        && slot.consultation_mode == req.mode.as_str()
}

/// Batas bayar untuk slot ini (`3208` bila sisa waktu kurang dari `M`; PB-07 < `M` dicatat).
fn hold_until(
    now: OffsetDateTime,
    slot: &BookingSlot,
    w: &BookingWindows,
) -> Result<OffsetDateTime, OrderingError> {
    match cdomain::hold_window(now, slot.start_at, slot.end_at, w) {
        HoldWindow::Until(t) => Ok(t),
        HoldWindow::TooShort => Err(OrderingError::SlotUnavailable),
        HoldWindow::Pb07BelowMinimum => {
            tracing::error!("pb_07_below_min_window");
            Err(OrderingError::SlotUnavailable)
        }
    }
}

/// Batas butir 13: jeda (`1006`) lalu jumlah pesanan menunggu bayar dengan penahanan aktif (`3226`).
async fn check_limits(
    conn: &mut PgConnection,
    limits: ConsultationBookingLimits,
    patient_id: Uuid,
    health_worker_id: Uuid,
    account_id: Uuid,
    now: OffsetDateTime,
) -> Result<(), OrderingError> {
    let endings = crepo::recent_endings(
        &mut *conn,
        patient_id,
        i64::from(limits.cooldown_after).saturating_mul(4).max(16),
    )
    .await
    .map_err(repo_err)?
    .into_iter()
    .filter_map(|e| {
        cdomain::ending_kind(
            e.from_status.as_deref(),
            &e.to_status,
            e.reason_code.as_deref(),
        )
        .map(|k| (k, e.created_at))
    })
    .collect::<Vec<(EndingKind, OffsetDateTime)>>();
    let cooldown =
        Duration::try_from(limits.cooldown).map_err(|_| OrderingError::Internal("cooldown"))?;
    if cdomain::cooldown_until(&endings, limits.cooldown_after, cooldown).is_some_and(|t| now < t) {
        security::rate_limited(Some(account_id), ROUTE_BOOKING);
        return Err(OrderingError::RateLimited);
    }
    let active = crepo::active_unpaid_orders(&mut *conn, patient_id, now)
        .await
        .map_err(repo_err)?;
    if i64::try_from(active.len()).unwrap_or(i64::MAX) >= limits.unpaid_per_account {
        return Err(OrderingError::ConsultationUnpaidLimit);
    }
    let mut same_worker = 0i64;
    for order_id in active {
        let s = consultation::session_of_order(&mut *conn, order_id)
            .await
            .map_err(db)?
            .ok_or(OrderingError::Internal("session_missing"))?;
        if s.health_worker_id == health_worker_id {
            same_worker += 1;
        }
    }
    if same_worker >= limits.unpaid_per_health_worker {
        return Err(OrderingError::ConsultationUnpaidLimit);
    }
    Ok(())
}

/// Harga yang akan disalin ke ringkasan pesanan.
struct Priced {
    rate_id: Uuid,
    price: catalog::ConsultationPrice,
}

/// Pemeriksaan baca-saja sebelum DEK dibuat (butir 3.3): slot, tenaga kesehatan, PPN profesi, harga, PB, batas.
async fn precheck(
    ctx: &ConsultationCtx<'_>,
    req: &ConsultationRequest,
    now: OffsetDateTime,
) -> Result<(BookingSlot, ReadyHealthWorker, Priced, BookingWindows), OrderingError> {
    let mut conn = ctx.pool.acquire().await.map_err(db)?;
    let slot = practitioner::booking_slot(&mut conn, req.consultation_slot_id)
        .await
        .map_err(db)?
        .filter(|s| slot_matches(s, req))
        .ok_or(OrderingError::SlotUnavailable)?;
    let hw = ready_health_worker(&mut conn, req.health_worker_id, false)
        .await?
        .ok_or(OrderingError::SlotUnavailable)?;
    if catalog::consultation_tax_treatment(&mut conn, &hw.profession)
        .await
        .map_err(catalog_err)?
        != Some(TaxTreatment::Exempt)
    {
        return Err(OrderingError::NotBookable);
    }
    let rate = practitioner::current_rate(&mut conn, hw.id, req.mode.as_str())
        .await
        .map_err(db)?
        .ok_or(OrderingError::NotBookable)?;
    let price = catalog::consultation_price(&mut conn, hw.partner_id, rate.fee_idr)
        .await
        .map_err(catalog_err)?
        .ok_or(OrderingError::NotBookable)?;
    if price.price_idr != req.quoted_price_idr {
        return Err(OrderingError::PriceChanged);
    }
    let windows = windows_at(&mut conn, now).await?;
    hold_until(now, &slot, &windows)?;
    Ok((
        slot,
        hw,
        Priced {
            rate_id: rate.id,
            price,
        },
        windows,
    ))
}

/// Kiriman ulang dengan kunci yang sama (butir 12): isian sama = pesanan itu; berbeda = `3006`.
async fn replay(
    ctx: &ConsultationCtx<'_>,
    patient_id: Uuid,
    key: Uuid,
    req: &ConsultationRequest,
) -> Result<Option<ConsultationView>, OrderingError> {
    let Some(stored) = crepo::stored_request(ctx.pool, patient_id, key)
        .await
        .map_err(repo_err)?
    else {
        // Kunci yang sama dipakai pesanan jenis lain milik pasien ini (unik per pasien + kunci).
        if crepo::request_key_taken(ctx.pool, patient_id, key)
            .await
            .map_err(repo_err)?
        {
            return Err(OrderingError::IdempotencyKeyReused);
        }
        return Ok(None);
    };
    let session = {
        let mut conn = ctx.pool.acquire().await.map_err(db)?;
        consultation::session_of_order(&mut conn, stored.order_id)
            .await
            .map_err(db)?
            .ok_or(OrderingError::Internal("session_missing"))?
    };
    let same = stored.care_recipient_id == Some(req.care_recipient_id)
        && stored.unit_price_idr == req.quoted_price_idr
        && session.health_worker_id == req.health_worker_id
        && session.consultation_slot_id == req.consultation_slot_id
        && session.consultation_mode == req.mode.as_str();
    if !same {
        return Err(OrderingError::IdempotencyKeyReused);
    }
    let keyring = ctx
        .booking
        .keyring
        .as_deref()
        .ok_or(OrderingError::Internal("keyring"))?;
    match consultation::chief_complaint_matches(
        ctx.pool,
        keyring,
        stored.order_id,
        req.chief_complaint.as_deref(),
    )
    .await
    .map_err(|e| match e {
        consultation::ConsultationError::Database => OrderingError::Database,
        consultation::ConsultationError::Internal(w) => OrderingError::Internal(w),
    })? {
        ComplaintComparison::Same => {}
        ComplaintComparison::Different | ComplaintComparison::KeyShredded => {
            return Err(OrderingError::IdempotencyKeyReused);
        }
    }
    detail_of(ctx, patient_id, stored.order_id).await.map(Some)
}

/// Galat di dalam transaksi pemesanan.
enum TxError {
    Fail(OrderingError),
    /// Pesanan lain dengan kunci yang sama tersimpan lebih dulu (kiriman ganda bersamaan).
    RequestTaken,
}

impl From<OrderingError> for TxError {
    fn from(e: OrderingError) -> Self {
        Self::Fail(e)
    }
}

fn tx_repo(e: RepoError) -> TxError {
    match e {
        RepoError::RequestTaken => TxError::RequestTaken,
        e => TxError::Fail(repo_err(e)),
    }
}

fn tx_system(e: SystemTransitionError) -> TxError {
    TxError::Fail(match e {
        SystemTransitionError::Unavailable => OrderingError::Database,
        SystemTransitionError::NotAllowed => OrderingError::SlotUnavailable,
        SystemTransitionError::Corrupt => OrderingError::Internal("takeover"),
    })
}

/// Semua data yang ditulis transaksi pemesanan.
struct Booking {
    patient_id: Uuid,
    key: Uuid,
    recipient: OwnedCareRecipient,
    req: ConsultationRequest,
    partner_id: Uuid,
    priced: Priced,
    windows: BookingWindows,
    /// Jam saat pemeriksaan sebelum transaksi (gerbang, batas, nomor pesanan).
    now: OffsetDateTime,
    /// Jam aplikasi; dibaca ulang sesudah slot dikunci untuk batas bayar, sisa waktu `M`, dan pengambilalihan (TD-1311).
    clock: Arc<dyn Clock>,
    drafts: DraftPolicy,
    session_id: Uuid,
    chat: (NewDataKey, DataKey),
    clinical: (NewDataKey, DataKey),
}

/// Butir 3.3: penahanan yang ada di slot. `Ok(events)` = boleh lanjut (dengan event pengambilalihan bila ada).
async fn take_over_hold(
    conn: &mut PgConnection,
    slot_id: Uuid,
    now: OffsetDateTime,
    principal: &Principal,
    context: &AuditContext,
) -> Result<Vec<AuditEvent>, TxError> {
    let Some(hold) = crepo::hold_on_slot(&mut *conn, slot_id)
        .await
        .map_err(tx_repo)?
    else {
        return Ok(Vec::new());
    };
    // Pengecualian urutan kunci: pesanan lama dikunci sesudah slot tanpa menunggu.
    let Some(status) = crepo::lock_state_skip_locked(&mut *conn, hold.order_id)
        .await
        .map_err(tx_repo)?
    else {
        return Err(OrderingError::SlotUnavailable.into());
    };
    if status == OrderStatus::AwaitingPayment.as_str() {
        if hold.expires_at > now {
            return Err(OrderingError::SlotUnavailable.into());
        }
        let (event, _) = expire_unpaid_consultation_in_tx(
            &mut *conn,
            hold.order_id,
            "pb_07_elapsed",
            principal.correlation_id(),
            context,
            now,
        )
        .await
        .map_err(tx_system)?;
        return Ok(vec![event]);
    }
    // Penahanan yatim (tidak boleh ada menurut 3.5): dihapus tanpa transisi.
    if crepo::delete_slot_hold(&mut *conn, hold.order_id, slot_id)
        .await
        .map_err(tx_repo)?
        == 1
    {
        tracing::warn!("consultation_hold_orphan");
    }
    Ok(Vec::new())
}

/// Event E-09 pesanan konsultasi dibuat (tanpa keluhan, profesi, atau harga).
fn created_event(
    principal: &Principal,
    context: &AuditContext,
    order_id: Uuid,
    care_recipient_id: Uuid,
    partner_id: Uuid,
) -> Result<AuditEvent, OrderingError> {
    Ok(AuditEvent::new(
        EventCode::E09,
        Code::new("patient_order_created").map_err(|_| OrderingError::Internal("audit_action"))?,
        actor(principal)?,
        ObjectRef::with_uuid(&PATIENT_ORDER_POLICY, order_id).version(1),
    )
    .subject(Subject::care_recipient(care_recipient_id))
    .tenant(partner_id)
    .outcome(Outcome::success())
    .context(context)
    .change(FieldChange::new(
        "status",
        None,
        Some(audit_value(OrderStatus::AwaitingPayment.as_str())?),
    ))
    .change(FieldChange::new(
        "order_kind",
        None,
        Some(audit_value(CONSULTATION_KIND)?),
    )))
}

fn quote(b: &Booking, account_id: Uuid, order_id: Uuid) -> NewConsultationQuote {
    let p = &b.priced.price;
    let (margin_rule_id, default_margin_id) = match p.margin_source {
        MarginSource::Rule(id) => (Some(id), None),
        MarginSource::Default(id) => (None, Some(id)),
    };
    let (margin_type, margin_percent_bp, margin_fixed_idr) = match p.margin {
        MarginTerms::PercentBp(bp) => ("percent", Some(bp), None),
        MarginTerms::FixedIdr(v) => ("fixed", None, Some(v)),
    };
    NewConsultationQuote {
        id: new_id(),
        account_id,
        order_id,
        consultation_rate_id: b.priced.rate_id,
        margin_rule_id,
        default_margin_id,
        margin_type,
        margin_percent_bp,
        margin_fixed_idr,
        unit_partner_price_idr: p.fee_idr,
        unit_margin_idr: p.margin_idr,
        unit_price_idr: p.price_idr,
    }
}

#[allow(clippy::too_many_lines)] // satu transaksi pemesanan yang dibaca berurutan (lihat dokumentasi modul)
async fn write_booking(
    conn: &mut PgConnection,
    principal: &Principal,
    context: &AuditContext,
    limits: ConsultationBookingLimits,
    b: &Booking,
) -> Result<(Uuid, Vec<AuditEvent>), TxError> {
    // (1) Kunci advisory 1501 per pasien di dalam gerbang persetujuan.
    let gate = privacy::booking_consent_gate_in_tx(conn, b.patient_id, b.now, b.drafts)
        .await
        .map_err(privacy_err)?;
    consent_gate(gate)?;
    let eligibility = profile::service_eligibility_in_tx(conn, &b.recipient)
        .await
        .map_err(profile_err)?;
    if !eligibility.can_book {
        return Err(OrderingError::IdentityNotApproved.into());
    }
    let account_id = principal.account_id();
    // Batas butir 13: penentu, sesudah kunci advisory (tanpa balapan antar-permintaan pasien yang sama).
    check_limits(
        conn,
        limits,
        b.patient_id,
        b.req.health_worker_id,
        account_id,
        b.now,
    )
    .await?;
    // (2) Tenaga kesehatan FOR SHARE: masih siap melayani dan klinik penaungnya sama dengan harga yang dihitung.
    let hw = ready_health_worker(conn, b.req.health_worker_id, true)
        .await?
        .filter(|h| h.partner_id == b.partner_id)
        .ok_or(OrderingError::SlotUnavailable)?;
    if catalog::consultation_tax_treatment(conn, &hw.profession)
        .await
        .map_err(catalog_err)?
        != Some(TaxTreatment::Exempt)
    {
        return Err(OrderingError::NotBookable.into());
    }
    // (4) Slot FOR UPDATE; 3.1 dihitung ulang dengan jam slot yang terkunci.
    let slot = practitioner::lock_booking_slot_in_tx(conn, b.req.consultation_slot_id)
        .await
        .map_err(db)?
        .filter(|s| slot_matches(s, &b.req))
        .ok_or(OrderingError::SlotUnavailable)?;
    // Jam dibaca ulang SESUDAH kunci slot didapat (TD-1311): `b.now` dibaca sebelum OpenBao dan sebelum menunggu kunci,
    // sehingga batas bayar, sisa waktu `M`, dan penilaian penahanan lama memakai jam saat slot benar-benar dipegang.
    let locked_now = micros(b.clock.now())?;
    let hold_until = hold_until(locked_now, &slot, &b.windows)?;
    let duration =
        cdomain::slot_minutes(slot.start_at, slot.end_at).ok_or(OrderingError::SlotUnavailable)?;
    let mut events = take_over_hold(conn, slot.id, locked_now, principal, context).await?;
    // (5) Tulisan.
    let order_id = new_id();
    let mut inserted = false;
    for _ in 0..NUMBER_ATTEMPTS {
        let number = domain::order_number(b.now, random()?);
        let order = NewOrder {
            id: order_id,
            account_id,
            order_number: &number,
            order_kind: CONSULTATION_KIND,
            patient_id: b.patient_id,
            care_recipient_id: b.recipient.care_recipient_id(),
            partner_id: b.partner_id,
            client_request_id: b.key,
        };
        if repo::insert_order(conn, &order).await.map_err(tx_repo)? {
            inserted = true;
            break;
        }
    }
    if !inserted {
        return Err(OrderingError::Internal("order_number_exhausted").into());
    }
    let mut store = repo::OrderStatusStore {
        conn: &mut *conn,
        order_id,
        order_kind: CONSULTATION_KIND,
        event_id: new_id(),
        actor_account_id: Some(account_id),
        actor_partner_id: None,
        reason_code: None,
        correlation_id: principal.correlation_id(),
        at: locked_now,
    };
    status_flow::transition(
        &mut store,
        &PatientConsultation,
        OrderStatus::AwaitingPayment,
    )
    .await
    .map_err(|e| match e {
        TransitionError::Store(e) => tx_repo(e),
        _ => TxError::Fail(OrderingError::Internal("order_status")),
    })?;
    for (row, _) in [&b.chat, &b.clinical] {
        insert_data_key(conn, row)
            .await
            .map_err(|_| OrderingError::Database)?;
    }
    consultation::insert_session_in_tx(
        conn,
        &NewSession {
            id: b.session_id,
            created_by: account_id,
            order_id,
            health_worker_id: slot.health_worker_id,
            consultation_slot_id: slot.id,
            consultation_mode: b.req.mode.as_str(),
            scheduled_start_at: slot.start_at,
            scheduled_end_at: slot.end_at,
            duration_minutes: duration,
            chief_complaint: b.req.chief_complaint.as_deref(),
            chat_key: &b.chat.1,
            clinical_key: &b.clinical.1,
        },
    )
    .await
    .map_err(|e| match e {
        consultation::ConsultationError::Database => OrderingError::Database,
        consultation::ConsultationError::Internal(w) => OrderingError::Internal(w),
    })?;
    crepo::insert_quote(conn, &quote(b, account_id, order_id))
        .await
        .map_err(tx_repo)?;
    crepo::insert_hold(conn, new_id(), order_id, slot.id, locked_now, hold_until)
        .await
        .map_err(tx_repo)?;
    events.push(created_event(
        principal,
        context,
        order_id,
        b.recipient.care_recipient_id(),
        b.partner_id,
    )?);
    Ok((order_id, events))
}

/// US-304 AC1: membuat pesanan konsultasi "Menunggu pembayaran" dengan slot ditahan sampai batas bayar. `true` =
/// pesanan baru; `false` = kiriman ulang dengan kunci dan isian yang sama. Pemanggil sudah lolos [`admit`].
pub(super) async fn create(
    ctx: &ConsultationCtx<'_>,
    principal: &Principal,
    key: Uuid,
    req: ConsultationRequest,
) -> Result<(ConsultationView, bool), OrderingError> {
    let ip = client_ip(principal)?;
    let patient_id = patient_of(ctx, principal).await?;
    if let Some(existing) = replay(ctx, patient_id, key, &req).await? {
        return Ok((existing, false));
    }
    let gate = privacy::booking_consent_gate(ctx.pool, ctx.clock, ctx.drafts, patient_id)
        .await
        .map_err(privacy_err)?;
    consent_gate(gate)?;
    let route = ROUTE_BOOKING;
    let recipient = owned_recipient_for(ctx, principal, route, req.care_recipient_id).await?;
    let eligibility =
        profile::service_eligibility(ctx.pool, principal, route, req.care_recipient_id)
            .await
            .map_err(profile_err)?;
    if !eligibility.can_book {
        return Err(OrderingError::IdentityNotApproved);
    }
    let now = micros(ctx.clock.now())?;
    let limits = ctx
        .booking
        .limits
        .ok_or(OrderingError::Internal("consultation_limits"))?;
    let (_slot, hw, priced, windows) = precheck(ctx, &req, now).await?;
    {
        let mut conn = ctx.pool.acquire().await.map_err(db)?;
        check_limits(
            &mut conn,
            limits,
            patient_id,
            req.health_worker_id,
            principal.account_id(),
            now,
        )
        .await?;
    }
    // Baru sesudah semua pemeriksaan murah lolos: dua DEK lewat OpenBao (tanpa transaksi terbuka).
    let keyring = ctx
        .booking
        .keyring
        .as_deref()
        .ok_or(OrderingError::Internal("keyring"))?;
    let session_id = new_id();
    let chat = keyring
        .create_data_key(Container::new(ContainerType::ConsultationChat, session_id))
        .await
        .map_err(|_| OrderingError::Unavailable)?;
    let clinical = keyring
        .create_data_key(Container::new(
            ContainerType::ConsultationClinical,
            session_id,
        ))
        .await
        .map_err(|_| OrderingError::Unavailable)?;
    let booking = Booking {
        patient_id,
        key,
        recipient,
        req: req.clone(),
        partner_id: hw.partner_id,
        priced,
        windows,
        now,
        clock: Arc::clone(&ctx.shared_clock),
        drafts: ctx.drafts,
        session_id,
        chat,
        clinical,
    };
    let context = AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::PatientApp).ip(ip),
    );
    let principal_c = principal.clone();
    let result = in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move { write_booking(conn, &principal_c, &context, limits, &booking).await })
    })
    .await;
    match result {
        Ok(order_id) => Ok((detail_of(ctx, patient_id, order_id).await?, true)),
        Err(AuditedTxError::Work(TxError::RequestTaken)) => replay(ctx, patient_id, key, &req)
            .await?
            .map(|v| (v, false))
            .ok_or(OrderingError::Internal("request_taken_missing")),
        Err(AuditedTxError::Work(TxError::Fail(e))) => Err(e),
        Err(AuditedTxError::Database { sqlstate }) => Err(match sqlstate.as_deref() {
            // Penahanan slot bersamaan (uqp_inventory_hold_consultation_slot_id) atau persaingan kunci.
            Some("23505" | "40001" | "40P01") => OrderingError::SlotUnavailable,
            _ => OrderingError::Database,
        }),
        Err(AuditedTxError::Audit(_)) => Err(OrderingError::Internal("audit")),
    }
}

async fn owned_recipient_for(
    ctx: &ConsultationCtx<'_>,
    principal: &Principal,
    route: &str,
    care_recipient_id: Uuid,
) -> Result<OwnedCareRecipient, OrderingError> {
    owned_recipient(
        &super::service::Ctx {
            pool: ctx.pool,
            clock: ctx.clock,
            outbound: None,
            drafts: ctx.drafts,
        },
        principal,
        route,
        care_recipient_id,
    )
    .await
}

/// Detail pesanan konsultasi `order_id` milik pasien `patient_id` (bentuk kueri kepemilikan butir 12).
pub(super) async fn detail_of(
    ctx: &ConsultationCtx<'_>,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<ConsultationView, OrderingError> {
    let mut conn = ctx.pool.acquire().await.map_err(db)?;
    let row = crepo::own_order(&mut conn, patient_id, order_id)
        .await
        .map_err(repo_err)?
        .ok_or(OrderingError::NotFound)?;
    let session = consultation::session_of_order(&mut conn, order_id)
        .await
        .map_err(db)?
        .ok_or(OrderingError::Internal("session_missing"))?;
    // Status konsultasi, bukan `OrderStatus` klinik/lab: "Berlangsung" dan "Tenaga kesehatan tidak hadir" sah (TD-1781).
    let status =
        ConsultationStatus::parse(&row.status).ok_or(OrderingError::Internal("order_status"))?;
    let awaiting = status == ConsultationStatus::AwaitingPayment;
    let now = ctx.clock.now();
    let refund = payment::patient_order_refunds(ctx.pool, &[order_id])
        .await
        .map_err(|_| OrderingError::Database)?
        .remove(&order_id);
    let non_refundable_cancellation = if awaiting {
        pb_01_at(&mut conn, now).await?.map(|pb_01| {
            cdomain::non_refundable_cancellation(now, session.scheduled_start_at, pb_01)
        })
    } else {
        None
    };
    Ok(ConsultationView {
        order_id: row.order_id,
        order_number: row.order_number,
        status,
        care_recipient_id: row.care_recipient_id,
        created_at: row.created_at,
        health_worker_id: session.health_worker_id,
        consultation_slot_id: session.consultation_slot_id,
        consultation_mode: session.consultation_mode,
        scheduled_start_at: session.scheduled_start_at,
        scheduled_end_at: session.scheduled_end_at,
        duration_minutes: session.duration_minutes,
        has_chief_complaint: session.has_chief_complaint,
        unit_price_idr: row.unit_price_idr,
        payment_due_at: if awaiting { row.hold_expires_at } else { None },
        non_refundable_cancellation,
        can_cancel_paid: status.shared().is_some_and(|s| {
            super::cancel_paid::patient_may_cancel_paid(s, now, session.scheduled_start_at)
        }),
        refund,
    })
}

/// Pola rute detail (catatan penolakan; bukan URL berisi ID).
const ROUTE_DETAIL: &str = "/patient/v1/consultation-bookings/{order_id}";

/// Detail pesanan konsultasi milik pemanggil. Pesanan akun lain dijawab `3001` yang sama dengan "tidak ada" dan
/// percobaannya dicatat E-05 hasil gagal dengan subjek penerima layanan pesanan itu (TD-1642, KU-03; pesanan
/// konsultasi termasuk data kesehatan, AB-70; pola `foreign_order`). Pemilik dibaca hanya di jalur "tidak ditemukan".
///
/// TD-1640 (US-310 AC2 "Audit: E-05", TC-US-310-2, AB-71): pesanan anggota keluarga (dewasa maupun anak, termasuk
/// yang sudah dihapus lunak, US-310 AC3) yang dibuka pemilik akun dicatat E-05 hasil berhasil dan di-commit sebelum
/// detail dikirim; gagal mencatat = tanpa detail (coding-standards §4.4 butir 2). Pesanan diri sendiri tidak diaudit
/// (E-05 hanya akses oleh pihak selain subjek, PRD §3.1).
pub(super) async fn detail(
    ctx: &ConsultationCtx<'_>,
    principal: &Principal,
    order_id: Uuid,
) -> Result<ConsultationView, OrderingError> {
    let patient_id = patient_of(ctx, principal).await?;
    let view = reported_if_foreign(
        detail_of(ctx, patient_id, order_id).await,
        ctx.pool,
        principal,
        ROUTE_DETAIL,
        patient_id,
        order_id,
        OrderFamily::Consultation,
    )
    .await?;
    record_family_access(ctx, principal, &view).await?;
    Ok(view)
}

/// E-05 hasil berhasil bila penerima layanan pesanan `view` adalah anggota keluarga pemanggil (lihat [`detail`]).
/// Relasi penerima layanan diperiksa ulang lewat modul profil (pertahanan berlapis, data kesehatan = `Sensitive`);
/// penerima layanan yang sudah dianonimkan (`None`) tidak lagi punya subjek, jadi tanpa event.
async fn record_family_access(
    ctx: &ConsultationCtx<'_>,
    principal: &Principal,
    view: &ConsultationView,
) -> Result<(), OrderingError> {
    let Some(care_recipient_id) = view.care_recipient_id else {
        return Ok(());
    };
    let owner = profile::care_recipient_owner_for_history(ctx.pool, care_recipient_id)
        .await
        .map_err(profile_err)?;
    let recipient = care_recipient_access(
        principal,
        ROUTE_DETAIL,
        care_recipient_id,
        owner,
        Sensitivity::Sensitive,
    )
    .map_err(|_| OrderingError::NotFound)?;
    if recipient.is_account_owner() {
        return Ok(());
    }
    let context = AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::PatientApp).ip(client_ip(principal)?),
    );
    let event = AuditEvent::new(
        EventCode::E05,
        Code::new("access").map_err(|_| OrderingError::Internal("audit_action"))?,
        actor(principal)?,
        ObjectRef::with_uuid(&PATIENT_ORDER_POLICY, view.order_id),
    )
    .subject(Subject::care_recipient(care_recipient_id))
    .outcome(Outcome::success())
    .context(&context);
    in_audited_tx(ctx.pool, ctx.clock, move |_conn| {
        Box::pin(async move { Ok::<_, OrderingError>(((), vec![event])) })
    })
    .await
    .map_err(|e| match e {
        AuditedTxError::Work(e) => e,
        AuditedTxError::Database { .. } => OrderingError::Database,
        AuditedTxError::Audit(_) => OrderingError::Internal("consultation_access_audit"),
    })
}
