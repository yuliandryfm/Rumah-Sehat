//! Use case pendaftaran klinik/lab pasien (US-402; dasar US-403 dan US-406). Modul kritis T1 (harga, penahanan
//! rekanan, ADR-014/ADR-015).
//!
//! Urutan `create` (KEPUTUSAN-125: tidak ada HTTP ke pihak ketiga selama transaksi database terbuka):
//! 1. Kunci idempotensi (KU-05): pesanan pasien dengan kunci yang sama → isian sama = pesanan itu (tanpa efek),
//!    isian berbeda = `3006`.
//! 2. Gerbang persetujuan pasien (`privacy::api::booking_consent_gate`): "Persetujuan ditarik" `3221`, "Pemrosesan
//!    dibatasi" `3222` (US-1601 AC2, US-1603 AC6, TD-708), versi teks berlaku belum disetujui `3220` (US-104 AC5,
//!    TD-736). Relasi penerima layanan (KU-03, `3001`), gerbang identitas US-107 (`3207`), pilihan layanan tampil (`3001`),
//!    layanan dapat dipesan (`RegistrationOffer::bookable`: harga tersedia dan "Bebas PPN", `3213`, KEPUTUSAN-2062/2063),
//!    harga bayar satu orang = harga yang ditampilkan (`3209`), slot ada di salinan A7.4 untuk pilihan layanan ini
//!    (`service_external_id` = ID pilihan layanan, KEPUTUSAN-2061) dan belum lewat (`3208`), PB-07 berlaku
//!    (gagal-tertutup `9003`). Semua tanpa efek.
//! 3. Pemeriksaan sinkron dan penahanan di sistem rekanan lewat [`PartnerOutboundPort`] dengan batas waktu (ADR-014
//!    butir 2 dan 5): belum terhubung, habis waktu, atau jawaban salah → KU-08 tanpa menulis apa pun; tidak tersedia
//!    → `3208`; harga rekanan menghasilkan harga bayar lain → `3209` (AB-15).
//! 4. Satu transaksi beraudit: gerbang persetujuan diulang sesudah kunci advisory persetujuan per pasien
//!    (`booking_consent_gate_in_tx`, berurutan dengan penarikan dan persetujuan ulang), gerbang US-107 diulang dengan
//!    kunci baris penerima layanan, lalu `patient_order`,
//!    status versi 1 "Menunggu pembayaran" lewat `status_flow`, `appointment` (dengan kode check-in), salinan harga
//!    tanpa PPN, `inventory_hold` sampai PB-07, dan event E-09.
//!
//! Tidak membuat pembayaran dan tidak memanggil gateway pembayaran (PT-36); pesan ke rekanan (US-1403) baru setelah
//! pembayaran.

use super::domain::{
    self, NUMBER_ATTEMPTS, OrderStatus, PatientCreates, RegistrationKind, RegistrationRequest,
};
use super::error::OrderingError;
use super::foreign_order::{OrderFamily, reported_if_foreign};
use super::repo::{self, ListFilter, NewAppointment, NewHold, NewOrder, NewQuote, RepoError};
use crate::modules::catalog::api::{
    self as catalog, BookingPartnerType, CatalogError, MarginSource, MarginTerms, OfferUnitPrice,
    PartnerCard,
};
use crate::modules::integration_gateway::api::{
    AvailabilityOutcome, AvailabilityRequest, CheckItem, OutboundError, PartnerHold,
    PartnerOutboundPort, SYNC_CHECK_TIMEOUT,
};
use crate::modules::payment::api as payment;
use crate::modules::platform::api::{self as platform, ParameterKey, ParameterUnit};
use crate::modules::privacy::api::{self as privacy, BookingConsent, DraftPolicy, PrivacyError};
use crate::modules::profile::api::{self as profile, ProfileError};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Subject, Value, in_audited_tx,
};
use authz::{OwnedCareRecipient, Principal, Sensitivity, care_recipient_access};
use envelope::Meta;
use foundation::{Clock, Uuid, new_id};
use sqlx::PgPool;
use status_flow::TransitionError;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

/// Rute untuk catatan penolakan otorisasi (security log).
pub(super) const ROUTE_CREATE: &str = "/patient/v1/clinic-lab-registrations";
const ROUTE_LIST: &str = "/patient/v1/clinic-lab-registrations";

/// Ukuran halaman bawaan dan maksimum riwayat (sama dengan daftar lain, coding-standards §2.5).
const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;

/// Kebijakan audit objek pesanan (non-klinis; tanpa data penerima layanan dan harga).
pub(super) static PATIENT_ORDER_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "patient_order",
    &[FieldRule::value("status"), FieldRule::value("order_kind")],
);

/// Port keluar ke rekanan untuk pemeriksaan sinkron. Tanpa pemasangan (`AppState::with_partner_outbound`) pemesanan
/// dijawab KU-08 (`9003`) tanpa efek, sama dengan rekanan yang belum terhubung.
pub struct RegistrationOutbound {
    /// Adaptor keluar (produksi: `integration_gateway::api::HttpsPartnerOutbound`).
    pub port: Arc<dyn PartnerOutboundPort>,
    /// Batas waktu pemeriksaan sinkron (ADR-014 butir 5: 5 detik; test boleh lebih pendek).
    pub timeout: Duration,
}

impl RegistrationOutbound {
    /// Batas waktu bawaan [`SYNC_CHECK_TIMEOUT`].
    pub fn new(port: Arc<dyn PartnerOutboundPort>) -> Self {
        Self {
            port,
            timeout: SYNC_CHECK_TIMEOUT,
        }
    }
}

/// Dependensi use case.
pub(super) struct Ctx<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: &'a dyn Clock,
    pub(super) outbound: Option<&'a RegistrationOutbound>,
    /// Kebijakan teks persetujuan draf (production menolak, KEPUTUSAN-289) untuk gerbang persetujuan.
    pub(super) drafts: DraftPolicy,
}

/// Pesanan pendaftaran untuk tampilan pasien.
#[derive(Debug, Clone)]
pub(super) struct OrderView {
    pub(super) order_id: Uuid,
    pub(super) order_number: String,
    pub(super) kind: RegistrationKind,
    pub(super) status: OrderStatus,
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) created_at: OffsetDateTime,
    pub(super) offer_id: Uuid,
    pub(super) service_name: String,
    pub(super) partner: Option<PartnerCard>,
    pub(super) scheduled_start_at: OffsetDateTime,
    pub(super) scheduled_end_at: OffsetDateTime,
    pub(super) time_zone: String,
    /// Hanya bila status "Terkonfirmasi" (US-403 AC1, AC3).
    pub(super) check_in_code: Option<String>,
    pub(super) unit_price_idr: i64,
    pub(super) tax_pending: bool,
    /// Batas pembayaran (penahanan PB-07) selama "Menunggu pembayaran".
    pub(super) payment_due_at: Option<OffsetDateTime>,
    /// Nama penerima layanan (US-403 AC1), termasuk anggota keluarga yang sudah dihapus (US-109 AC3); diisi [`decorate`].
    pub(super) care_recipient_name: Option<String>,
    /// Total yang dibayar (US-406 AC1) dari modul `payment`; `None` bila belum ada tangkapan dana. Diisi [`decorate`].
    pub(super) total_paid_idr: Option<i64>,
    /// Pasien dapat membatalkan sekarang (KEPUTUSAN-2030, TD-1162): aturan yang sama dengan `POST .../cancel`
    /// ([`super::cancel::patient_may_cancel`]). Diisi [`decorate`].
    pub(super) can_cancel: bool,
    /// Pasien dapat membatalkan pesanan yang sudah dibayar sekarang (US-805, `POST .../{order_id}/cancel-paid`):
    /// aturan yang sama dengan [`super::cancel_paid::patient_may_cancel_paid`]. Diisi [`decorate`].
    pub(super) can_cancel_paid: bool,
    /// Refund terbaru pesanan ini (US-806, US-808) dari modul `payment`; `None` bila belum ada. Diisi [`decorate`].
    pub(super) refund: Option<payment::PatientRefundSummary>,
}

pub(super) fn profile_err(e: ProfileError) -> OrderingError {
    match e {
        ProfileError::NotFound => OrderingError::NotFound,
        ProfileError::Database => OrderingError::Database,
        _ => OrderingError::Internal("profile"),
    }
}

pub(super) fn privacy_err(e: PrivacyError) -> OrderingError {
    match e {
        PrivacyError::Unavailable | PrivacyError::RateLimited => OrderingError::Database,
        PrivacyError::Internal(what) => OrderingError::Internal(what),
    }
}

/// Keputusan gerbang persetujuan → galat pemesanan tanpa efek (US-104 AC5, US-1601 AC2, US-1603 AC6).
pub(super) fn consent_gate(gate: BookingConsent) -> Result<(), OrderingError> {
    match gate {
        BookingConsent::Allowed => Ok(()),
        BookingConsent::ConsentWithdrawn => Err(OrderingError::ConsentWithdrawn),
        BookingConsent::ProcessingRestricted => Err(OrderingError::ProcessingRestricted),
        BookingConsent::CurrentVersionNotAccepted => Err(OrderingError::ConsentNotAccepted),
    }
}

pub(super) fn catalog_err(e: CatalogError) -> OrderingError {
    match e {
        CatalogError::Database => OrderingError::Database,
        _ => OrderingError::Internal("catalog"),
    }
}

pub(super) fn repo_err(e: RepoError) -> OrderingError {
    match e {
        RepoError::Unavailable => OrderingError::Database,
        RepoError::Corrupt => OrderingError::Internal("order_row"),
        RepoError::RequestTaken => OrderingError::Internal("request_taken"),
        RepoError::Other => OrderingError::Internal("order_write"),
    }
}

pub(super) fn client_ip(principal: &Principal) -> Result<IpAddr, OrderingError> {
    principal.client_ip().ok_or_else(|| {
        tracing::error!(route = ROUTE_CREATE, "client_ip_missing");
        OrderingError::Internal("client_ip_missing")
    })
}

pub(super) fn actor(principal: &Principal) -> Result<Actor, OrderingError> {
    let code = |v: &str| Code::new(v).map_err(|_| OrderingError::Internal("actor"));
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

pub(super) fn audit_value(v: &str) -> Result<Value, OrderingError> {
    Value::code(v).map_err(|_| OrderingError::Internal("audit_value"))
}

/// Event E-09 pesanan dibuat (PRD US-402 "Audit: E-08, E-09"; E-08 baru saat pembayaran dibuat, PT-36).
fn created_event(
    principal: &Principal,
    context: &AuditContext,
    order_id: Uuid,
    kind: RegistrationKind,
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
        Some(audit_value(kind.as_str())?),
    )))
}

pub(super) async fn patient_id(
    ctx: &Ctx<'_>,
    principal: &Principal,
) -> Result<Uuid, OrderingError> {
    profile::patient_id_of_account(ctx.pool, principal.account_id())
        .await
        .map_err(profile_err)?
        .ok_or(OrderingError::NotFound)
}

pub(super) async fn owned_recipient(
    ctx: &Ctx<'_>,
    principal: &Principal,
    route: &str,
    care_recipient_id: Uuid,
) -> Result<OwnedCareRecipient, OrderingError> {
    let owner = profile::care_recipient_owner(ctx.pool, care_recipient_id)
        .await
        .map_err(profile_err)?;
    care_recipient_access(
        principal,
        route,
        care_recipient_id,
        owner,
        Sensitivity::NonSensitive,
    )
    .map_err(|_| OrderingError::NotFound)
}

/// Kiriman ulang dengan kunci yang sama: isian sama = pesanan yang sudah ada; berbeda = `3006` (KU-05).
async fn replay(
    ctx: &Ctx<'_>,
    patient_id: Uuid,
    key: Uuid,
    req: &RegistrationRequest,
) -> Result<Option<OrderView>, OrderingError> {
    let Some(stored) = repo::stored_request(ctx.pool, patient_id, key)
        .await
        .map_err(repo_err)?
    else {
        return Ok(None);
    };
    let same = stored.care_recipient_id == Some(req.care_recipient_id)
        && stored.offer_id == req.offer_id
        && stored.slot_external_id == req.slot_external_id
        && stored.unit_price_idr == req.quoted_price_idr;
    if !same {
        return Err(OrderingError::IdempotencyKeyReused);
    }
    own_order(ctx, patient_id, stored.order_id).await.map(Some)
}

pub(super) fn parameter_duration(value: i64, unit: ParameterUnit) -> Option<time::Duration> {
    let secs_per = match unit {
        ParameterUnit::Minute => 60,
        ParameterUnit::Hour => 3_600,
        ParameterUnit::Day => 86_400,
        _ => return None,
    };
    (value > 0)
        .then(|| value.checked_mul(secs_per))
        .flatten()
        .map(time::Duration::seconds)
}

/// Batas penahanan PB-07 dari `now` (gagal-tertutup bila belum ada nilai berlaku).
async fn hold_until(ctx: &Ctx<'_>, now: OffsetDateTime) -> Result<OffsetDateTime, OrderingError> {
    let key = ParameterKey::new("pb_07", "").ok_or(OrderingError::Internal("pb_07_key"))?;
    let mut conn = ctx
        .pool
        .acquire()
        .await
        .map_err(|_| OrderingError::Database)?;
    let value = platform::business_parameter_at(&mut conn, key, now)
        .await
        .map_err(|_| OrderingError::Database)?
        .ok_or_else(|| {
            tracing::error!("pb_07_missing");
            OrderingError::Unavailable
        })?;
    let d = parameter_duration(value.value, value.unit).ok_or(OrderingError::Internal("pb_07"))?;
    now.checked_add(d).ok_or(OrderingError::Internal("pb_07"))
}

/// Hasil pemeriksaan sinkron yang diterima: penahanan dan harga bayar final.
struct Held {
    hold: PartnerHold,
    price: OfferUnitPrice,
}

async fn check_partner(
    ctx: &Ctx<'_>,
    principal: &Principal,
    partner_id: Uuid,
    request: AvailabilityRequest,
    base: &OfferUnitPrice,
    quoted_price_idr: i64,
) -> Result<Held, OrderingError> {
    let outbound = ctx
        .outbound
        .ok_or(OrderingError::Partner(OutboundError::NotConfigured))?;
    let outcome = tokio::time::timeout(
        outbound.timeout,
        outbound
            .port
            .check_availability(partner_id, &request, principal.correlation_id()),
    )
    .await
    .map_err(|_| OrderingError::Partner(OutboundError::Timeout { transmitted: true }))?
    .map_err(OrderingError::Partner)?;
    let invalid = OrderingError::Partner(OutboundError::InvalidResponse { status: None });
    let (hold, quotes) = match outcome {
        AvailabilityOutcome::Unavailable { .. } => return Err(OrderingError::SlotUnavailable),
        AvailabilityOutcome::Held { hold, quotes } => (hold, quotes),
    };
    let [quote] = quotes.as_slice() else {
        return Err(invalid);
    };
    if !quote.available || hold.partner_id() != partner_id {
        return Err(invalid);
    }
    let unit_partner_price = quote.unit_price_idr.ok_or(invalid)?;
    // AB-15: harga rekanan terbaru dengan margin yang sama; harga bayar lain = tidak memesan.
    let price = catalog::quote_with_partner_price(base, unit_partner_price)
        .ok_or(OrderingError::PriceChanged)?;
    if price.unit_price_idr != quoted_price_idr {
        return Err(OrderingError::PriceChanged);
    }
    Ok(Held { hold, price })
}

pub(super) fn random<const N: usize>() -> Result<[u8; N], OrderingError> {
    let mut b = [0u8; N];
    crypto::fill_random(&mut b).map_err(|_| OrderingError::Internal("random"))?;
    Ok(b)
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

/// Semua data yang ditulis transaksi pemesanan.
struct Booking {
    patient_id: Uuid,
    key: Uuid,
    kind: RegistrationKind,
    recipient: OwnedCareRecipient,
    partner_id: Uuid,
    offer_id: Uuid,
    service_name: String,
    service_external_id: String,
    slot_external_id: String,
    start_at: OffsetDateTime,
    end_at: OffsetDateTime,
    time_zone: String,
    price: OfferUnitPrice,
    hold: PartnerHold,
    now: OffsetDateTime,
    hold_until: OffsetDateTime,
    drafts: DraftPolicy,
}

fn quote_columns(
    p: &OfferUnitPrice,
) -> (
    Option<Uuid>,
    Option<Uuid>,
    &'static str,
    Option<i32>,
    Option<i64>,
) {
    let (rule, default) = match p.margin_source {
        MarginSource::Rule(id) => (Some(id), None),
        MarginSource::Default(id) => (None, Some(id)),
    };
    match p.margin {
        MarginTerms::PercentBp(bp) => (rule, default, "percent", Some(bp), None),
        MarginTerms::FixedIdr(v) => (rule, default, "fixed", None, Some(v)),
    }
}

async fn write_booking(
    conn: &mut sqlx::PgConnection,
    principal: &Principal,
    b: &Booking,
) -> Result<Uuid, TxError> {
    // Gerbang persetujuan diulang sesudah kunci advisory per pasien (penarikan atau persetujuan ulang bersamaan
    // berjalan berurutan dengan transaksi ini).
    let gate = privacy::booking_consent_gate_in_tx(conn, b.patient_id, b.now, b.drafts)
        .await
        .map_err(privacy_err)?;
    consent_gate(gate)?;
    // US-107 diulang dengan kunci baris penerima layanan (status identitas dapat berubah sejak pemeriksaan awal).
    let eligibility = profile::service_eligibility_in_tx(conn, &b.recipient)
        .await
        .map_err(profile_err)?;
    if !eligibility.can_book {
        return Err(OrderingError::IdentityNotApproved.into());
    }
    let account_id = principal.account_id();
    let order_id = new_id();
    let mut inserted = false;
    for _ in 0..NUMBER_ATTEMPTS {
        let number = domain::order_number(b.now, random()?);
        let order = NewOrder {
            id: order_id,
            account_id,
            order_number: &number,
            order_kind: b.kind.as_str(),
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
        order_kind: b.kind.as_str(),
        event_id: new_id(),
        actor_account_id: Some(account_id),
        actor_partner_id: None,
        reason_code: None,
        correlation_id: principal.correlation_id(),
        at: b.now,
    };
    status_flow::transition(&mut store, &PatientCreates, OrderStatus::AwaitingPayment)
        .await
        .map_err(|e| match e {
            TransitionError::Store(e) => tx_repo(e),
            _ => TxError::Fail(OrderingError::Internal("order_status")),
        })?;
    let mut appointment_saved = false;
    for _ in 0..NUMBER_ATTEMPTS {
        let code = domain::check_in_code(random()?);
        let a = NewAppointment {
            id: new_id(),
            account_id,
            order_id,
            order_kind: b.kind.as_str(),
            partner_id: b.partner_id,
            offer_id: b.offer_id,
            service_external_id: &b.service_external_id,
            slot_external_id: &b.slot_external_id,
            service_name: &b.service_name,
            start_at: b.start_at,
            end_at: b.end_at,
            time_zone: &b.time_zone,
            check_in_code: &code,
        };
        if repo::insert_appointment(conn, &a).await.map_err(tx_repo)? {
            appointment_saved = true;
            break;
        }
    }
    if !appointment_saved {
        return Err(OrderingError::Internal("check_in_code_exhausted").into());
    }
    let (margin_rule_id, default_margin_id, margin_type, margin_percent_bp, margin_fixed_idr) =
        quote_columns(&b.price);
    repo::insert_quote(
        conn,
        &NewQuote {
            id: new_id(),
            account_id,
            order_id,
            offer_id: b.offer_id,
            partner_service_price_id: b.price.partner_service_price_id,
            margin_rule_id,
            default_margin_id,
            margin_type,
            margin_percent_bp,
            margin_fixed_idr,
            unit_partner_price_idr: b.price.unit_partner_price_idr,
            unit_margin_idr: b.price.unit_margin_idr,
            unit_price_idr: b.price.unit_price_idr,
        },
    )
    .await
    .map_err(tx_repo)?;
    repo::insert_hold(
        conn,
        &NewHold {
            id: new_id(),
            order_id,
            partner_id: b.partner_id,
            slot_external_id: &b.slot_external_id,
            partner_hold_ref: b.hold.hold_id(),
            created_at: b.now,
            expires_at: b.hold_until,
        },
    )
    .await
    .map_err(tx_repo)?;
    Ok(order_id)
}

/// US-402 AC1: membuat pendaftaran "Menunggu pembayaran" dengan slot ditahan selama PB-07. `true` = pesanan baru;
/// `false` = kiriman ulang dengan kunci dan isian yang sama.
pub(super) async fn create(
    ctx: &Ctx<'_>,
    principal: &Principal,
    key: Uuid,
    req: RegistrationRequest,
) -> Result<(OrderView, bool), OrderingError> {
    let ip = client_ip(principal)?;
    let patient_id = patient_id(ctx, principal).await?;
    if let Some(existing) = replay(ctx, patient_id, key, &req).await? {
        return Ok((existing, false));
    }
    // US-104 AC5, US-1601 AC2, US-1603 AC6: sebelum data penerima layanan dibaca dan sebelum rekanan dihubungi.
    let gate = privacy::booking_consent_gate(ctx.pool, ctx.clock, ctx.drafts, patient_id)
        .await
        .map_err(privacy_err)?;
    consent_gate(gate)?;
    let recipient = owned_recipient(ctx, principal, ROUTE_CREATE, req.care_recipient_id).await?;
    let eligibility =
        profile::service_eligibility(ctx.pool, principal, ROUTE_CREATE, req.care_recipient_id)
            .await
            .map_err(profile_err)?;
    if !eligibility.can_book {
        return Err(OrderingError::IdentityNotApproved);
    }
    let offer = catalog::registration_offer(ctx.pool, req.offer_id)
        .await
        .map_err(catalog_err)?
        .ok_or(OrderingError::NotFound)?;
    // KEPUTUSAN-2062/2063: layanan tanpa harga atau belum "Bebas PPN" tidak dapat dibayar; tolak sebelum slot ditahan.
    if !offer.bookable() {
        return Err(OrderingError::NotBookable);
    }
    let base = offer.price.ok_or(OrderingError::NotBookable)?;
    if base.unit_price_idr != req.quoted_price_idr {
        return Err(OrderingError::PriceChanged);
    }
    // Presisi mikrodetik PostgreSQL: batas penahanan yang dikirim ke rekanan sama persis dengan yang disimpan.
    let now = ctx.clock.now();
    let now = now
        .replace_nanosecond(now.nanosecond() / 1_000 * 1_000)
        .map_err(|_| OrderingError::Internal("clock"))?;
    let slot = catalog::booking_slot(
        ctx.pool,
        offer.partner_id,
        offer.offer_id,
        &req.slot_external_id,
    )
    .await
    .map_err(catalog_err)?
    // Kuota tidak dikirim rekanan (`None`) = diputuskan pemeriksaan sinkron.
    .filter(|s| s.start_at > now && s.available_count.is_none_or(|n| n > 0))
    .ok_or(OrderingError::SlotUnavailable)?;
    let hold_until = hold_until(ctx, now).await?;
    let request = AvailabilityRequest {
        request_id: key,
        hold_until,
        items: vec![CheckItem::Slot {
            service_external_id: slot.service_external_id.clone(),
            slot_external_id: slot.external_id.clone(),
        }],
    };
    let held = check_partner(
        ctx,
        principal,
        offer.partner_id,
        request,
        &base,
        req.quoted_price_idr,
    )
    .await?;
    let kind = match offer.partner_type {
        BookingPartnerType::Clinic => RegistrationKind::Clinic,
        BookingPartnerType::Lab => RegistrationKind::Lab,
    };
    let booking = Booking {
        patient_id,
        key,
        kind,
        recipient,
        partner_id: offer.partner_id,
        offer_id: offer.offer_id,
        service_name: offer.service_name,
        service_external_id: slot.service_external_id,
        slot_external_id: slot.external_id,
        start_at: slot.start_at,
        end_at: slot.end_at,
        time_zone: slot.time_zone,
        price: held.price,
        hold: held.hold,
        now,
        hold_until,
        drafts: ctx.drafts,
    };
    let context = AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::PatientApp).ip(ip),
    );
    let principal_c = principal.clone();
    let result = in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            let order_id = write_booking(conn, &principal_c, &booking).await?;
            let event = created_event(
                &principal_c,
                &context,
                order_id,
                booking.kind,
                booking.recipient.care_recipient_id(),
                booking.partner_id,
            )?;
            Ok((order_id, vec![event]))
        })
    })
    .await;
    match result {
        Ok(order_id) => Ok((own_order(ctx, patient_id, order_id).await?, true)),
        Err(AuditedTxError::Work(TxError::RequestTaken)) => {
            // Kiriman ganda bersamaan: yang pertama menang; yang kedua diperlakukan sebagai kiriman ulang.
            replay(ctx, patient_id, key, &req)
                .await?
                .map(|v| (v, false))
                .ok_or(OrderingError::Internal("request_taken_missing"))
        }
        Err(AuditedTxError::Work(TxError::Fail(e))) => Err(e),
        Err(AuditedTxError::Database { .. }) => Err(OrderingError::Database),
        Err(AuditedTxError::Audit(_)) => Err(OrderingError::Internal("audit")),
    }
}

async fn partner_map(
    ctx: &Ctx<'_>,
    ids: Vec<Uuid>,
) -> Result<HashMap<Uuid, PartnerCard>, OrderingError> {
    let mut ids = ids;
    ids.sort_unstable();
    ids.dedup();
    Ok(catalog::partner_cards(ctx.pool, &ids)
        .await
        .map_err(catalog_err)?
        .into_iter()
        .map(|c| (c.id, c))
        .collect())
}

fn view(r: repo::OrderRow, partner: Option<PartnerCard>) -> Result<OrderView, OrderingError> {
    let status = OrderStatus::parse(&r.status).ok_or(OrderingError::Internal("order_status"))?;
    let kind =
        RegistrationKind::parse(&r.order_kind).ok_or(OrderingError::Internal("order_kind"))?;
    Ok(OrderView {
        order_id: r.order_id,
        order_number: r.order_number,
        kind,
        status,
        care_recipient_id: r.care_recipient_id,
        created_at: r.created_at,
        offer_id: r.offer_id,
        service_name: r.service_name,
        partner,
        scheduled_start_at: r.scheduled_start_at,
        scheduled_end_at: r.scheduled_end_at,
        time_zone: r.time_zone,
        check_in_code: status.check_in_code_valid().then_some(r.check_in_code),
        unit_price_idr: r.unit_price_idr,
        tax_pending: r.tax_pending,
        payment_due_at: (status == OrderStatus::AwaitingPayment)
            .then_some(r.hold_expires_at)
            .flatten(),
        care_recipient_name: None,
        total_paid_idr: None,
        can_cancel: false,
        can_cancel_paid: false,
        refund: None,
    })
}

/// Melengkapi tampilan pesanan milik pasien `patient_id` dengan nama penerima layanan (modul `profile`, hanya penerima
/// milik pasien ini) dan total yang dibayar (modul `payment`, nominal tangkapan dana). Semua `views` wajib milik
/// `patient_id` (sudah disaring query pemiliknya).
async fn decorate(
    ctx: &Ctx<'_>,
    patient_id: Uuid,
    views: &mut [OrderView],
) -> Result<(), OrderingError> {
    if views.is_empty() {
        return Ok(());
    }
    let mut recipient_ids: Vec<Uuid> = views.iter().filter_map(|v| v.care_recipient_id).collect();
    recipient_ids.sort_unstable();
    recipient_ids.dedup();
    let names = profile::care_recipient_names(ctx.pool, patient_id, &recipient_ids)
        .await
        .map_err(profile_err)?;
    let order_ids: Vec<Uuid> = views.iter().map(|v| v.order_id).collect();
    let totals = payment::patient_order_paid_totals(ctx.pool, &order_ids)
        .await
        .map_err(|_| OrderingError::Database)?;
    // KEPUTUSAN-2030: instruksi bayar hanya relevan bagi pesanan yang statusnya masih dapat dibatalkan.
    let cancellable: Vec<Uuid> = views
        .iter()
        .filter(|v| super::cancel::patient_may_cancel(v.status, false))
        .map(|v| v.order_id)
        .collect();
    let blocked =
        payment::patient_orders_with_active_instruction(ctx.pool, &cancellable, ctx.clock.now())
            .await
            .map_err(|_| OrderingError::Database)?;
    let refunds = payment::patient_order_refunds(ctx.pool, &order_ids)
        .await
        .map_err(|_| OrderingError::Database)?;
    let now = ctx.clock.now();
    for v in views.iter_mut() {
        v.care_recipient_name = v.care_recipient_id.and_then(|id| names.get(&id).cloned());
        v.total_paid_idr = totals.get(&v.order_id).copied();
        v.can_cancel = super::cancel::patient_may_cancel(v.status, blocked.contains(&v.order_id));
        v.can_cancel_paid =
            super::cancel_paid::patient_may_cancel_paid(v.status, now, v.scheduled_start_at);
        v.refund = refunds.get(&v.order_id).copied();
    }
    Ok(())
}

pub(super) async fn own_order(
    ctx: &Ctx<'_>,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<OrderView, OrderingError> {
    let row = repo::own_order(ctx.pool, patient_id, order_id)
        .await
        .map_err(repo_err)?
        .ok_or(OrderingError::NotFound)?;
    let mut partners = partner_map(ctx, vec![row.partner_id]).await?;
    let partner = partners.remove(&row.partner_id);
    let mut views = [view(row, partner)?];
    decorate(ctx, patient_id, &mut views).await?;
    let [v] = views;
    Ok(v)
}

/// Pola rute detail pendaftaran (catatan penolakan; bukan URL berisi ID).
const ROUTE_DETAIL: &str = "/patient/v1/clinic-lab-registrations/{order_id}";

/// US-403/US-406: detail pendaftaran milik pemanggil. Pesanan pasien lain = `3001` identik dengan "tidak ada" dan
/// percobaannya dicatat E-05 hasil gagal (KU-03, TD-1941, pola `foreign_order` KEPUTUSAN-2862).
pub(super) async fn detail(
    ctx: &Ctx<'_>,
    principal: &Principal,
    order_id: Uuid,
) -> Result<OrderView, OrderingError> {
    let patient_id = patient_id(ctx, principal).await?;
    reported_if_foreign(
        own_order(ctx, patient_id, order_id).await,
        ctx.pool,
        principal,
        ROUTE_DETAIL,
        patient_id,
        order_id,
        OrderFamily::Registration,
    )
    .await
}

/// Filter daftar dari query.
pub(super) struct ListQuery {
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) status: Option<OrderStatus>,
    pub(super) after: Option<Uuid>,
    pub(super) limit: Option<i64>,
}

/// US-406 (dasar): riwayat pendaftaran klinik/lab milik pemanggil, terbaru dulu. Penerima layanan akun lain = `3001`.
pub(super) async fn list(
    ctx: &Ctx<'_>,
    principal: &Principal,
    q: ListQuery,
) -> Result<(Vec<OrderView>, Meta), OrderingError> {
    let limit = match q.limit {
        None => DEFAULT_PAGE_SIZE,
        Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => n,
        Some(_) => {
            return Err(OrderingError::Validation(vec![envelope::FieldError::new(
                "limit",
                "out_of_range",
                "Jumlah item harus 1 sampai 100",
            )]));
        }
    };
    if let Some(id) = q.care_recipient_id {
        owned_recipient(ctx, principal, ROUTE_LIST, id).await?;
    }
    let patient_id = patient_id(ctx, principal).await?;
    let mut rows = repo::list_own(
        ctx.pool,
        &ListFilter {
            patient_id,
            care_recipient_id: q.care_recipient_id,
            status: q.status.map(OrderStatus::as_str),
            after: q.after,
            fetch: limit.saturating_add(1),
        },
    )
    .await
    .map_err(repo_err)?;
    let keep = usize::try_from(limit).map_err(|_| OrderingError::Internal("limit"))?;
    let has_more = rows.len() > keep;
    rows.truncate(keep);
    let next_cursor = has_more
        .then(|| rows.last().map(|r| r.order_id.hyphenated().to_string()))
        .flatten();
    let partners = partner_map(ctx, rows.iter().map(|r| r.partner_id).collect()).await?;
    let mut items = rows
        .into_iter()
        .map(|r| {
            let p = partners.get(&r.partner_id).cloned();
            view(r, p)
        })
        .collect::<Result<Vec<_>, _>>()?;
    decorate(ctx, patient_id, &mut items).await?;
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// Batas baris pesanan terdampak (tanpa paginasi): lebih dari ini = galat, peringatan tidak dipotong diam-diam.
const SCHEDULED_MAX: i64 = 200;

/// Pesanan terjadwal yang sudah dibayar dan belum dimulai (pendaftaran klinik/lab "Terkonfirmasi"): yang akan
/// dibatalkan dengan aturan pembatalan pasien bila butir persetujuan utama ditarik (US-1601 AC3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledPaidOrder {
    /// ID pesanan.
    pub order_id: Uuid,
    /// Nomor pesanan yang dibaca manusia.
    pub order_number: String,
    /// `clinic_registration` | `lab_registration`.
    pub order_kind: &'static str,
    /// Penerima layanan.
    pub care_recipient_id: Option<Uuid>,
    /// Nama layanan (salinan saat memesan).
    pub service_name: String,
    /// Jadwal mulai.
    pub scheduled_start_at: OffsetDateTime,
    /// Jadwal selesai.
    pub scheduled_end_at: OffsetDateTime,
    /// Zona waktu rekanan (IANA).
    pub time_zone: String,
}

/// US-1601 AC3: pesanan terjadwal terbayar yang belum dimulai milik pasien `patient_id`, jadwal terdekat dulu.
/// Pemanggil (modul `privacy`) sudah memastikan `patient_id` milik akun pemanggil.
pub async fn scheduled_paid_orders(
    pool: &PgPool,
    patient_id: Uuid,
) -> Result<Vec<ScheduledPaidOrder>, OrderingError> {
    let rows = repo::confirmed_scheduled(pool, patient_id, SCHEDULED_MAX.saturating_add(1))
        .await
        .map_err(repo_err)?;
    if i64::try_from(rows.len()).unwrap_or(i64::MAX) > SCHEDULED_MAX {
        return Err(OrderingError::Internal("scheduled_orders_over_limit"));
    }
    rows.into_iter()
        .map(|r| {
            let kind = RegistrationKind::parse(&r.order_kind)
                .ok_or(OrderingError::Internal("order_kind"))?;
            Ok(ScheduledPaidOrder {
                order_id: r.order_id,
                order_number: r.order_number,
                order_kind: kind.as_str(),
                care_recipient_id: r.care_recipient_id,
                service_name: r.service_name,
                scheduled_start_at: r.scheduled_start_at,
                scheduled_end_at: r.scheduled_end_at,
                time_zone: r.time_zone,
            })
        })
        .collect()
}

/// US-109 AC2: penerima layanan `care_recipient_id` masih punya pesanan terjadwal yang sudah dibayar dan belum selesai
/// ("Terkonfirmasi" atau "Check-in", [`OrderStatus::is_paid_and_open`]). Dipanggil modul `profile` di transaksi
/// penghapusan anggota keluarga sesudah baris anggota keluarga dikunci; pemanggil sudah memastikan relasi akun.
pub async fn care_recipient_has_paid_open_order_in_tx(
    conn: &mut sqlx::PgConnection,
    care_recipient_id: Uuid,
) -> Result<bool, OrderingError> {
    repo::care_recipient_has_order_in(conn, care_recipient_id, &OrderStatus::paid_and_open_codes())
        .await
        .map_err(repo_err)
}

/// US-207 AC3: pasien `patient_id` masih punya pesanan yang sudah dibayar dan belum selesai (status yang sama dengan
/// [`care_recipient_has_paid_open_order_in_tx`], semua penerima layanan pasien itu). Dipanggil modul `identity` di
/// transaksi penonaktifan sesudah baris akun dikunci; penonaktifan ditolak selama hasilnya `true`.
pub async fn patient_has_paid_open_order_in_tx(
    conn: &mut sqlx::PgConnection,
    patient_id: Uuid,
) -> Result<bool, OrderingError> {
    repo::patient_has_order_in(conn, patient_id, &OrderStatus::paid_and_open_codes())
        .await
        .map_err(repo_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: PB-07 (satuan parameter → durasi; nilai tidak positif gagal-tertutup)
    #[test]
    fn parameter_duration_converts_units() {
        assert_eq!(
            parameter_duration(30, ParameterUnit::Minute),
            Some(time::Duration::minutes(30))
        );
        assert_eq!(
            parameter_duration(2, ParameterUnit::Hour),
            Some(time::Duration::hours(2))
        );
        assert_eq!(parameter_duration(0, ParameterUnit::Minute), None);
        assert_eq!(parameter_duration(i64::MAX, ParameterUnit::Day), None);
    }
}
