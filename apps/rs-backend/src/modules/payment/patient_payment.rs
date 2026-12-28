//! Pembayaran pesanan pendaftaran klinik/lab oleh pasien lewat payment gateway (US-802 slice 2, US-801 AC1/AC5,
//! US-402 AC2; KEPUTUSAN-1797: DOKU simulasi di balik port [`PaymentGateway`]). Modul kritis T1 (pembayaran, ADR-015).
//!
//! - [`options`]: ringkasan pembayaran satu pesanan: harga layanan (satu angka), PPN (Rp0, hanya layanan "Bebas PPN"
//!   yang ditawari pembayaran, lihat `ordering::api::payable_registration`), metode bertarif segmen pasien berlaku
//!   beserta biaya transaksi dan total yang dihitung server (AB-12: QRIS Rp0 bagi pasien), batas bayar PB-07, dan
//!   percobaan terakhir (percobaan `pending` yang lewat masa berlaku tampil `expired`), serta ringkasan aturan
//!   pembatalan PB-01 (US-801 AC3, `ordering::api::cancellation_terms`): nilai berlaku sekarang selama menunggu
//!   pembayaran, nilai terkunci di harga yang dibayar sesudahnya (AB-17, TD-1041).
//!   Pesanan "Menunggu pembayaran" milik akun yang gerbang persetujuannya menolak (lihat [`start`]) tidak ditawari
//!   metode (`payable = false`).
//! - [`start`]: membuat percobaan dengan kunci idempotensi dari aplikasi (UUID, juga `Request-Id` DOKU). Urutan:
//!   (1) kepemilikan pesanan (pesanan pasien lain = `3001`), lalu isian; kiriman ulang dengan kunci yang sama
//!   mengembalikan percobaan itu (KU-05, sebelum gerbang, pola KEPUTUSAN-1779); (2) pemeriksaan dan kutipan di luar
//!   transaksi: pesanan "Menunggu pembayaran" dan PB-07 belum habis (`3210`), gerbang persetujuan pasien
//!   (`privacy::api::booking_consent_gate`, TD-739: "Persetujuan ditarik" `3221`, "Pemrosesan dibatasi" `3222`, versi
//!   teks berlaku belum disetujui `3220`; US-1601 AC2, US-1603 AC6, US-104 AC4/AC5), harga tersedia (`3213`), metode
//!   bertarif (`3211`), tarif dan total sama dengan yang disetujui pasien (`3212`, US-801 AC5); (3) satu transaksi
//!   beraudit: gerbang persetujuan diulang sesudah kunci advisory persetujuan per pasien
//!   (`booking_consent_gate_in_tx`, berurutan dengan penarikan dan persetujuan ulang), lalu mengunci proyeksi pesanan
//!   lalu percobaan: percobaan `pending` sebelumnya ditutup (`expired` bila lewat masa berlaku,
//!   `cancelled` alasan `method_switched` bila pasien berganti metode, US-802 AC4), harga terkunci (DD A8.6, AB-17) dan
//!   percobaan `pending` ditulis sebelum penyedia dipanggil (ADR-015 butir 5); (4) instruksi lama dibatalkan di penyedia
//!   bila didukung (best-effort; simulasi menjawab `Unsupported`); (5) penyedia dipanggil tanpa transaksi terbuka
//!   (KEPUTUSAN-125). Ditolak penyedia (4xx) = percobaan `failed`. Penyedia tidak terjangkau = `4001`/`4002`, percobaan
//!   tetap `pending`; kiriman ulang dengan kunci yang sama memakai `Request-Id` yang sama (replay).
//! - [`settle_from_status`]: cek status ke penyedia untuk percobaan `pending`; gagal/kedaluwarsa menurut penyedia menutup
//!   percobaan supaya pasien dapat memilih metode lain (US-802 AC4). Dibayar tidak pernah ditetapkan di sini: hanya lewat
//!   pemroses notifikasi dan penerima kanal pasien (`patient_payment_sink`).
//! - Halaman bayar simulasi ([`simulation_view`], [`simulate`]): hanya bila layanan dipasang dalam mode simulasi
//!   (KEPUTUSAN-1773/1797, ditolak di production); di luar itu `404` `3001`.
//!
//! Tanpa pembagian dana (A12.7, US-803) dan tanpa jurnal (TD-131): `CreatePayment.settlement` kosong.

use super::doku_simulation::{SIMULATION_PROVIDER, SimulatedOutcome};
use super::domain::{AttemptRules, AttemptStatus};
use super::error::PatientPaymentError as E;
use super::fee::{PatientMethodCharge, patient_charges};
use super::fee_service::patient_fees_at;
use super::gateway::{
    CreatePayment, DueMinutes, GatewayError, GatewayPaymentStatus, PaymentGateway,
    PaymentInstruction, PaymentMethodCode,
};
use super::notification_job::{ProcessOutcome, SinkOutcome};
use super::patient_payment_config::PatientPayments;
use super::patient_payment_repo::{
    self as repo, ATTEMPT_KEY_UNIQUE, ATTEMPT_ORDER_OPEN, ATTEMPT_PENDING_UNIQUE,
    ATTEMPT_REF_UNIQUE, ATTEMPT_WITHIN_HOLD, AttemptRepoError, AttemptRow, AttemptStatusStore,
    NewAttempt,
};
use super::reference::GatewayOrderRef;
use crate::modules::ordering::api::{
    self as ordering, CancellationTerms, LockedFee, OrderingError, PayableKind,
    PayableRegistration, RegistrationPrice,
};
use crate::modules::privacy::api::{self as privacy, BookingConsent, DraftPolicy, PrivacyError};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::Principal;
use foundation::{Clock, CorrelationId, Idr, Sensitive, Uuid, new_id};
use sqlx::{Connection, PgPool};
use time::{Date, OffsetDateTime};

/// Pola rute (security log; bukan URL berisi ID).
pub(super) const ATTEMPTS_ROUTE: &str =
    "/patient/v1/clinic-lab-registrations/{order_id}/payment-attempts";
pub(super) const SIMULATION_ROUTE: &str = "/patient/v1/payment-simulations/{gateway_order_ref}";

/// Percobaan referensi `PP-` saat bentrok (pola nomor pesanan, skema fisik §8).
const REF_ATTEMPTS: usize = 5;
/// Alfabet 32 karakter (skema fisik §8, KEPUTUSAN-107): tanpa I, L, O, U.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Kebijakan audit percobaan pembayaran pasien (ADR-009 butir 7). Tanpa referensi DOKU, URL halaman pembayaran, dan ID
/// transaksi penyedia.
pub(super) static ATTEMPT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "payment_attempt",
    &[
        FieldRule::value("status"),
        FieldRule::value("patient_order_id"),
        FieldRule::value("method_code"),
        FieldRule::value("service_price_idr"),
        FieldRule::value("transaction_fee_idr"),
        FieldRule::value("amount_idr"),
        FieldRule::value("reason_code"),
        FieldRule::value("outcome"),
    ],
);

/// Satu metode yang ditawarkan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MethodOption {
    pub(super) fee_id: Uuid,
    pub(super) method_code: String,
    pub(super) display_name: String,
    pub(super) transaction_fee_idr: i64,
    pub(super) total_idr: i64,
}

/// Percobaan untuk pasien (tanpa referensi DOKU dan bagian rekanan).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AttemptView {
    pub(super) id: Uuid,
    pub(super) method_code: String,
    pub(super) amount_idr: i64,
    /// Status efektif: `pending` yang lewat masa berlaku tampil `expired`.
    pub(super) status: AttemptStatus,
    pub(super) created_at: OffsetDateTime,
    pub(super) expires_at: OffsetDateTime,
}

/// Ringkasan pembayaran satu pesanan (US-801 AC1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PaymentOptions {
    pub(super) order_id: Uuid,
    pub(super) payable: bool,
    /// Harga layanan (satu angka); kosong bila belum dapat dibayar.
    pub(super) service_price_idr: Option<i64>,
    /// PPN pesanan; Rp0 untuk layanan "Bebas PPN" (satu-satunya yang ditawari pembayaran).
    pub(super) tax_idr: Option<i64>,
    pub(super) methods: Vec<MethodOption>,
    pub(super) payment_due_at: Option<OffsetDateTime>,
    pub(super) attempt: Option<AttemptView>,
    /// Aturan pembatalan (US-801 AC3); hanya saat pesanan menunggu pembayaran dan PB-01 berlaku.
    pub(super) cancellation: Option<CancellationTerms>,
}

/// Isian pembuatan percobaan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StartInput {
    pub(super) idempotency_key: Uuid,
    pub(super) method_code: String,
    /// Tarif yang dilihat pasien.
    pub(super) payment_method_fee_id: Uuid,
    /// Total yang disetujui pasien (US-801 AC5).
    pub(super) total_idr: i64,
}

/// Percobaan dengan tautan halaman pembayaran.
#[derive(Debug)]
pub(super) struct StartedPayment {
    pub(super) attempt: AttemptView,
    pub(super) payment_url: Sensitive<String>,
}

/// Rincian halaman bayar simulasi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SimulationView {
    pub(super) gateway_order_ref: String,
    pub(super) order_id: Uuid,
    pub(super) order_number: String,
    pub(super) attempt: AttemptView,
}

fn db(e: &sqlx::Error) -> E {
    match e.as_database_error().and_then(|d| d.code()) {
        // Konflik kunci/serialisasi aman diulang.
        Some(c) if c == "40001" || c == "40P01" || c == "55P03" => E::StatusConflict,
        _ => E::Database,
    }
}

fn dbe(e: sqlx::Error) -> E {
    db(&e)
}

fn constraint(e: &sqlx::Error) -> Option<&str> {
    e.as_database_error().and_then(|d| d.constraint())
}

fn corrupt(what: &'static str) -> E {
    E::Internal(what)
}

fn ordering_err(e: OrderingError) -> E {
    match e {
        OrderingError::NotFound => E::NotFound,
        OrderingError::Database | OrderingError::Unavailable => E::Database,
        // Pemeriksaan ulang pesanan konsultasi di transaksi percobaan (ADR-038 butir 3.6, 4): tenaga kesehatan tidak
        // siap melayani = `3210`; PPN profesi bukan "Bebas PPN" = `3213`.
        OrderingError::SlotUnavailable => E::OrderNotPayable,
        OrderingError::NotBookable => E::NotReady,
        _ => E::Internal("ordering"),
    }
}

fn privacy_err(e: PrivacyError) -> E {
    match e {
        PrivacyError::Unavailable | PrivacyError::RateLimited => E::Database,
        PrivacyError::Internal(what) => E::Internal(what),
    }
}

/// Keputusan gerbang persetujuan → galat pembayaran tanpa efek (TD-739; US-104 AC5, US-1601 AC2, US-1603 AC6).
fn consent_gate(gate: BookingConsent) -> Result<(), E> {
    match gate {
        BookingConsent::Allowed => Ok(()),
        BookingConsent::ConsentWithdrawn => Err(E::ConsentWithdrawn),
        BookingConsent::ProcessingRestricted => Err(E::ProcessingRestricted),
        BookingConsent::CurrentVersionNotAccepted => Err(E::ConsentNotAccepted),
    }
}

pub(super) fn parse_status(s: &str) -> Result<AttemptStatus, E> {
    AttemptStatus::parse(s).ok_or_else(|| corrupt("attempt_status"))
}

pub(super) fn effective(
    status: AttemptStatus,
    expires: OffsetDateTime,
    now: OffsetDateTime,
) -> AttemptStatus {
    if status == AttemptStatus::Pending && expires <= now {
        AttemptStatus::Expired
    } else {
        status
    }
}

fn view(r: &AttemptRow, now: OffsetDateTime) -> Result<AttemptView, E> {
    Ok(AttemptView {
        id: r.id,
        method_code: r.payment_method_code.clone(),
        amount_idr: r.amount_idr,
        status: effective(parse_status(&r.status)?, r.expires_at, now),
        created_at: r.created_at,
        expires_at: r.expires_at,
    })
}

/// Referensi DOKU `PP-YYMMDD-XXXXXX` dari tanggal WIB jam database (sama dengan CHECK
/// `ck_payment_attempt_gateway_order_ref_date`).
pub(super) fn attempt_ref(date_wib: Date, random: [u8; 6]) -> String {
    let mut s = format!(
        "PP-{:02}{:02}{:02}-",
        date_wib.year().rem_euclid(100),
        u8::from(date_wib.month()),
        date_wib.day()
    );
    for b in random {
        s.push(
            ALPHABET
                .get(usize::from(b & 31))
                .copied()
                .map_or('0', char::from),
        );
    }
    s
}

/// Masa berlaku instruksi dalam menit: paling lama `max_minutes`, dan tidak melewati batas penahanan slot PB-07 (US-802
/// AC4). `None` = PB-07 habis atau kurang dari satu menit lagi.
pub(super) fn instruction_minutes(
    now: OffsetDateTime,
    hold_until: Option<OffsetDateTime>,
    max_minutes: u32,
) -> Option<u32> {
    let hold = hold_until?;
    let left = (hold - now).whole_minutes();
    let left = u32::try_from(left).ok()?;
    let m = left.min(max_minutes);
    (m >= 1).then_some(m)
}

/// Biaya metode bertarif berlaku (jam database) untuk harga layanan. Galat perhitungan = tanpa metode (dicatat).
async fn charges(pool: &PgPool, service_total: i64) -> Result<Vec<PatientMethodCharge>, E> {
    let mut conn = pool.acquire().await.map_err(dbe)?;
    let at = repo::db_now(&mut conn).await.map_err(dbe)?;
    let fees = patient_fees_at(&mut conn, at)
        .await
        .map_err(|_| E::Database)?;
    match patient_charges(&fees, Idr::new(service_total)) {
        Ok(c) => Ok(c
            .into_iter()
            .filter(|c| {
                let ok = PaymentMethodCode::parse(&c.method_code).is_ok();
                if !ok {
                    tracing::error!(method = %c.method_code, "patient_payment_method_code_invalid");
                }
                ok
            })
            .collect()),
        Err(_) => {
            tracing::error!("patient_payment_charges_failed");
            Ok(Vec::new())
        }
    }
}

fn payable_minutes(
    reg: &PayableRegistration,
    kind: PayableKind,
    now: OffsetDateTime,
    max_minutes: u32,
) -> Result<u32, E> {
    if !reg.awaiting_payment {
        return Err(E::OrderNotPayable);
    }
    instruction_minutes(now, kind.payment_deadline(reg.hold_expires_at), max_minutes)
        .ok_or(E::OrderNotPayable)
}

/// Ringkasan pembayaran pesanan milik pemanggil (US-801 AC1).
pub(super) async fn options(
    pool: &PgPool,
    clock: &dyn Clock,
    payments: Option<&PatientPayments>,
    drafts: DraftPolicy,
    principal: &Principal,
    order_id: Uuid,
    kind: PayableKind,
) -> Result<PaymentOptions, E> {
    let reg = ordering::payable_order(pool, principal.account_id(), order_id, kind)
        .await
        .map_err(ordering_err)?;
    let now = clock.now();
    let attempt = {
        let mut conn = pool.acquire().await.map_err(dbe)?;
        repo::latest_attempt(&mut conn, order_id)
            .await
            .map_err(dbe)?
            .map(|r| view(&r, now))
            .transpose()?
    };
    let max = payments.map_or(1, PatientPayments::max_instruction_minutes);
    let mut payable = payable_minutes(&reg, kind, now, max).is_ok();
    // TD-739: akun yang ditolak gerbang persetujuan tidak ditawari metode (alasannya di `GET /patient/v1/consent-status`).
    if payable {
        payable = privacy::booking_consent_gate(pool, clock, drafts, reg.patient_id)
            .await
            .map_err(privacy_err)?
            .allowed();
    }
    let price = match reg.price {
        RegistrationPrice::Ready(p) => Some(p),
        RegistrationPrice::TaxNotSupported | RegistrationPrice::Unavailable => None,
    };
    let methods = match (payments, price) {
        (Some(_), Some(p)) if payable => charges(pool, p.price_total_idr)
            .await?
            .into_iter()
            .map(|c| MethodOption {
                fee_id: c.fee_id,
                method_code: c.method_code,
                display_name: c.display_name,
                transaction_fee_idr: c.transaction_fee.get(),
                total_idr: c.total.get(),
            })
            .collect(),
        _ => Vec::new(),
    };
    let cancellation = ordering::cancellation_terms(pool, &reg, now)
        .await
        .map_err(ordering_err)?;
    Ok(PaymentOptions {
        order_id,
        payable: payable && price.is_some() && payments.is_some(),
        service_price_idr: price.map(|p| p.price_total_idr),
        tax_idr: price.map(|_| 0),
        methods,
        payment_due_at: reg
            .awaiting_payment
            .then_some(reg.hold_expires_at)
            .flatten(),
        attempt,
        cancellation,
    })
}

fn patient_actor(principal: &Principal) -> Result<Actor, E> {
    let code = |v: &str| Code::new(v).map_err(|_| E::Internal("actor"));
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

fn patient_context(principal: &Principal, route: &'static str) -> Result<AuditContext, E> {
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!(route = route, "client_ip_missing");
        E::Internal("client_ip_missing")
    })?;
    Ok(AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::PatientApp).ip(ip),
    ))
}

pub(super) fn code_value(v: &str) -> Result<Value, E> {
    Value::code(v).map_err(|_| E::Internal("audit_value"))
}

/// Event E-08 perubahan status percobaan.
#[allow(clippy::too_many_arguments)] // satu event lengkap: pelaku, konteks, rekanan, objek, versi, transisi, alasan
pub(super) fn attempt_event(
    actor: Actor,
    context: &AuditContext,
    partner_id: Option<Uuid>,
    attempt_id: Uuid,
    version: i32,
    from: Option<AttemptStatus>,
    to: AttemptStatus,
    reason: Option<&'static str>,
) -> Result<AuditEvent, E> {
    let action = Code::new(match to {
        AttemptStatus::Pending => "payment_attempt_created",
        AttemptStatus::Succeeded => "payment_attempt_succeeded",
        AttemptStatus::Failed => "payment_attempt_failed",
        AttemptStatus::Expired => "payment_attempt_expired",
        AttemptStatus::Cancelled => "payment_attempt_cancelled",
    })
    .map_err(|_| E::Internal("audit_action"))?;
    let mut e = AuditEvent::new(
        EventCode::E08,
        action,
        actor,
        ObjectRef::with_uuid(&ATTEMPT_POLICY, attempt_id).version(version),
    )
    .outcome(Outcome::success())
    .context(context)
    .change(FieldChange::new(
        "status",
        from.map(|f| code_value(f.as_str())).transpose()?,
        Some(code_value(to.as_str())?),
    ));
    if let Some(p) = partner_id {
        e = e.tenant(p);
    }
    if let Some(r) = reason {
        e = e.change(FieldChange::new("reason_code", None, Some(code_value(r)?)));
    }
    Ok(e)
}

fn status_error(e: status_flow::TransitionError<AttemptStatus, AttemptRepoError>) -> E {
    use status_flow::TransitionError as T;
    match e {
        T::NotAllowed { .. } | T::Contended => E::StatusConflict,
        T::ProjectionMismatch => {
            tracing::error!("payment_attempt_projection_mismatch");
            E::Internal("status_projection_mismatch")
        }
        T::Store(AttemptRepoError::NotFound | AttemptRepoError::Corrupt) | T::VersionOverflow => {
            corrupt("attempt_corrupt")
        }
        T::Store(AttemptRepoError::Database) => E::Database,
    }
}

/// Galat di dalam transaksi pembuatan.
enum StartFail {
    Payment(E),
    /// Kunci idempotensi sudah dipakai transaksi lain yang menang bersaing: diperlakukan sebagai kiriman ulang.
    KeyTaken,
}

impl From<E> for StartFail {
    fn from(e: E) -> Self {
        Self::Payment(e)
    }
}

fn insert_error(e: &sqlx::Error) -> StartFail {
    match constraint(e) {
        Some(ATTEMPT_KEY_UNIQUE) => StartFail::KeyTaken,
        Some(ATTEMPT_ORDER_OPEN | ATTEMPT_WITHIN_HOLD) => E::OrderNotPayable.into(),
        Some(ATTEMPT_PENDING_UNIQUE) => E::StatusConflict.into(),
        _ => db(e).into(),
    }
}

/// Percobaan yang ditutup di transaksi pembuatan (dibatalkan di penyedia sesudah commit bila didukung).
struct Started {
    attempt_id: Uuid,
    superseded: Option<String>,
}

/// Membuat (atau mengirim ulang) percobaan pembayaran pesanan milik pemanggil. Lihat dokumentasi modul.
#[allow(clippy::too_many_arguments)] // satu titik masuk untuk dua jenis pesanan; semua argumen wajib
pub(super) async fn start(
    pool: &PgPool,
    clock: &dyn Clock,
    payments: Option<&PatientPayments>,
    drafts: DraftPolicy,
    principal: &Principal,
    order_id: Uuid,
    kind: PayableKind,
    input: Result<StartInput, E>,
) -> Result<StartedPayment, E> {
    // Kepemilikan diperiksa sebelum isian dinilai: pesanan pasien lain (atau jenis lain di rute ini) selalu `404`.
    let reg = ordering::payable_order(pool, principal.account_id(), order_id, kind)
        .await
        .map_err(ordering_err)?;
    let input = input?;
    let payments = payments.ok_or(E::NotReady)?;
    let actor = patient_actor(principal)?;
    let context = patient_context(principal, ATTEMPTS_ROUTE)?;
    let existing = {
        let mut conn = pool.acquire().await.map_err(dbe)?;
        repo::attempt_by_key(&mut conn, input.idempotency_key)
            .await
            .map_err(dbe)?
    };
    if let Some(row) = existing {
        return replay(
            pool,
            clock,
            payments,
            &context,
            principal.correlation_id(),
            reg.partner_id,
            &input,
            row,
        )
        .await;
    }
    let now = clock.now();
    let max = payments.max_instruction_minutes();
    payable_minutes(&reg, kind, now, max)?;
    // TD-739: sebelum harga dikutip dan sebelum apa pun ditulis atau penyedia dihubungi.
    let patient_id = reg.patient_id;
    consent_gate(
        privacy::booking_consent_gate(pool, clock, drafts, patient_id)
            .await
            .map_err(privacy_err)?,
    )?;
    let RegistrationPrice::Ready(price) = reg.price else {
        tracing::warn!(patient_order_id = %order_id, "patient_payment_price_not_ready");
        return Err(E::NotReady);
    };
    let charge = charges(pool, price.price_total_idr)
        .await?
        .into_iter()
        .find(|c| c.method_code == input.method_code)
        .ok_or(E::MethodUnavailable)?;
    if charge.fee_id != input.payment_method_fee_id || charge.total.get() != input.total_idr {
        return Err(E::TotalChanged);
    }
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    let provider = payments.gateway().provider();
    let partner_id = reg.partner_id;
    let (tx_actor, tx_context) = (actor.clone(), context.clone());
    let key = input.idempotency_key;
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            // Gerbang persetujuan diulang sesudah kunci advisory per pasien (penarikan atau persetujuan ulang yang
            // bersamaan berjalan berurutan dengan transaksi ini), sebelum proyeksi pesanan dikunci.
            let gate = privacy::booking_consent_gate_in_tx(&mut *conn, patient_id, now, drafts)
                .await
                .map_err(privacy_err)?;
            consent_gate(gate)?;
            let locked = ordering::lock_payable_in_tx(&mut *conn, order_id, kind)
                .await
                .map_err(ordering_err)?
                .ok_or(E::NotFound)?;
            // Klik ganda serentak dengan kunci sama: pemenang kunci pesanan sudah menulis percobaan.
            if repo::attempt_by_key(&mut *conn, key)
                .await
                .map_err(dbe)?
                .is_some()
            {
                return Err(StartFail::KeyTaken);
            }
            if !locked.awaiting_payment {
                return Err(E::OrderNotPayable.into());
            }
            let minutes =
                instruction_minutes(now, kind.payment_deadline(locked.hold_expires_at), max)
                    .ok_or(E::OrderNotPayable)?;
            let mut events = Vec::new();
            let mut superseded = None;
            if let Some(open) = repo::pending_attempt(&mut *conn, order_id)
                .await
                .map_err(dbe)?
            {
                // US-802 AC4: berganti metode menutup percobaan sebelumnya.
                let (to, reason, actor_account) = if open.expires_at <= now {
                    (AttemptStatus::Expired, "instruction_expired", None)
                } else {
                    (
                        AttemptStatus::Cancelled,
                        "method_switched",
                        Some(account_id),
                    )
                };
                let mut store = AttemptStatusStore {
                    conn: &mut *conn,
                    attempt_id: open.id,
                    order_id,
                    actor_account_id: actor_account,
                    reason_code: Some(reason),
                    correlation_id,
                };
                let step = status_flow::transition(&mut store, &AttemptRules, to)
                    .await
                    .map_err(status_error)?;
                let who = if actor_account.is_some() {
                    tx_actor.clone()
                } else {
                    Actor::system()
                };
                events.push(attempt_event(
                    who,
                    &tx_context,
                    Some(partner_id),
                    open.id,
                    step.version,
                    Some(AttemptStatus::Pending),
                    to,
                    Some(reason),
                )?);
                if to == AttemptStatus::Cancelled {
                    superseded = Some(open.gateway_order_ref.clone());
                }
            }
            let lock_id = ordering::insert_price_lock_in_tx(
                &mut *conn,
                account_id,
                order_id,
                &price,
                &LockedFee {
                    payment_method_fee_id: charge.fee_id,
                    method_code: &charge.method_code,
                    transaction_fee_idr: charge.transaction_fee.get(),
                    expected_mdr_idr: charge.expected_mdr.map(Idr::get),
                    total_idr: charge.total.get(),
                },
                now,
            )
            .await
            .map_err(ordering_err)?;
            let date = repo::db_date_wib(&mut *conn).await.map_err(dbe)?;
            let attempt_id = new_id();
            let due_minutes = i32::try_from(minutes).map_err(|_| corrupt("due_minutes"))?;
            let expires = now + time::Duration::minutes(i64::from(minutes));
            let mut inserted = false;
            for _ in 0..REF_ATTEMPTS {
                let mut random = [0u8; 6];
                crypto::fill_random(&mut random).map_err(|_| corrupt("attempt_rng"))?;
                let reference = attempt_ref(date, random);
                let mut sp = conn.begin().await.map_err(dbe)?;
                let r = repo::insert_attempt(
                    &mut sp,
                    &NewAttempt {
                        id: attempt_id,
                        created_by: account_id,
                        order_id,
                        lock_id,
                        idempotency_key: key,
                        provider,
                        gateway_order_ref: &reference,
                        method_code: &charge.method_code,
                        amount_idr: charge.total.get(),
                        due_minutes,
                        expires_at: expires,
                    },
                )
                .await;
                match r {
                    Ok(()) => {
                        sp.commit().await.map_err(dbe)?;
                        inserted = true;
                        break;
                    }
                    Err(e) if constraint(&e) == Some(ATTEMPT_REF_UNIQUE) => {
                        sp.rollback().await.map_err(dbe)?;
                    }
                    Err(e) => return Err(insert_error(&e)),
                }
            }
            if !inserted {
                return Err(corrupt("attempt_ref_exhausted").into());
            }
            let mut store = AttemptStatusStore {
                conn: &mut *conn,
                attempt_id,
                order_id,
                actor_account_id: Some(account_id),
                reason_code: None,
                correlation_id,
            };
            let step = status_flow::transition(&mut store, &AttemptRules, AttemptStatus::Pending)
                .await
                .map_err(status_error)?;
            let idr = |v: i64| Value::Idr(Idr::new(v));
            events.push(
                attempt_event(
                    tx_actor,
                    &tx_context,
                    Some(partner_id),
                    attempt_id,
                    step.version,
                    None,
                    AttemptStatus::Pending,
                    None,
                )?
                .change(FieldChange::new(
                    "patient_order_id",
                    None,
                    Some(Value::Uuid(order_id)),
                ))
                .change(FieldChange::new(
                    "method_code",
                    None,
                    Some(code_value(&charge.method_code.to_ascii_lowercase())?),
                ))
                .change(FieldChange::new(
                    "service_price_idr",
                    None,
                    Some(idr(price.price_total_idr)),
                ))
                .change(FieldChange::new(
                    "transaction_fee_idr",
                    None,
                    Some(idr(charge.transaction_fee.get())),
                ))
                .change(FieldChange::new(
                    "amount_idr",
                    None,
                    Some(idr(charge.total.get())),
                )),
            );
            Ok((
                Started {
                    attempt_id,
                    superseded,
                },
                events,
            ))
        })
    })
    .await;
    match result {
        Ok(s) => {
            tracing::info!(
                patient_order_id = %order_id,
                payment_attempt_id = %s.attempt_id,
                "patient_payment_attempt_created"
            );
            if let Some(old) = s.superseded {
                cancel_at_gateway(payments.gateway(), &old).await;
            }
        }
        Err(AuditedTxError::Work(StartFail::KeyTaken)) => {}
        Err(AuditedTxError::Work(StartFail::Payment(e))) => return Err(e),
        Err(AuditedTxError::Audit(_)) => return Err(E::Internal("audit")),
        Err(AuditedTxError::Database { sqlstate }) => {
            return Err(match sqlstate.as_deref() {
                Some("40001" | "40P01" | "55P03") => E::StatusConflict,
                _ => E::Database,
            });
        }
    }
    let row = {
        let mut conn = pool.acquire().await.map_err(dbe)?;
        repo::attempt_by_key(&mut conn, key)
            .await
            .map_err(dbe)?
            .ok_or_else(|| corrupt("attempt_missing"))?
    };
    replay(
        pool,
        clock,
        payments,
        &context,
        correlation_id,
        partner_id,
        &input,
        row,
    )
    .await
}

/// Instruksi pembayaran pesanan pada saat pasien membatalkan pesanan "Menunggu pembayaran" (PRD §3.6 transisi bersama,
/// KEPUTUSAN-2240).
#[derive(Debug)]
pub enum InstructionOnCancel {
    /// Tidak ada percobaan `pending`.
    Absent,
    /// Masih ada percobaan `pending` yang belum lewat masa berlakunya: dana masih dapat masuk, pembatalan instruksi di
    /// penyedia tidak tersedia (DOKU Checkout `Unsupported`) dan refund belum dibangun (TD-749), sehingga pembatalan
    /// pesanan ditolak (pola US-1920 AC10).
    Active,
    /// Percobaan `pending` yang sudah lewat masa berlakunya ditutup `expired` oleh sistem (alasan `instruction_expired`,
    /// sama dengan berganti metode); event E-08 ditulis pemanggil di transaksi yang sama.
    LapsedClosed(Box<AuditEvent>),
}

/// Aturan tunggal KEPUTUSAN-2030/2240: instruksi `pending` yang masa berlakunya `expires_at` belum lewat pada `now`
/// menahan pembatalan pasien. Dipakai pembatalan ([`instruction_on_cancel_in_tx`]) dan penanda `can_cancel` detail
/// pendaftaran ([`orders_with_active_instruction`]), sehingga keduanya tidak pernah berbeda.
pub(super) fn instruction_blocks_cancel(expires_at: OffsetDateTime, now: OffsetDateTime) -> bool {
    expires_at > now
}

/// Pesanan di antara `order_ids` yang instruksi pembayarannya masih menahan pembatalan pasien pada `now`
/// ([`instruction_blocks_cancel`]). Hanya baca, tanpa kunci: penanda tampilan; pembatalan tetap memeriksa ulang di
/// transaksinya.
pub(super) async fn orders_with_active_instruction(
    pool: &sqlx::PgPool,
    order_ids: &[Uuid],
    now: OffsetDateTime,
) -> Result<std::collections::HashSet<Uuid>, E> {
    if order_ids.is_empty() {
        return Ok(std::collections::HashSet::new());
    }
    Ok(repo::pending_expiries(pool, order_ids)
        .await
        .map_err(dbe)?
        .into_iter()
        .filter(|r| instruction_blocks_cancel(r.expires_at, now))
        .map(|r| r.patient_order_id)
        .collect())
}

/// Memeriksa (dan merapikan) instruksi pembayaran pesanan `order_id` di transaksi pembatalan pasien `conn`. Pemanggil
/// sudah mengunci proyeksi pesanan (`FOR UPDATE`, urutan kunci sama dengan pembuatan percobaan dan penerima notifikasi),
/// sehingga percobaan baru tidak dapat dibuat bersamaan. `now` dari `Clock` (pembanding sama dengan [`start`]).
pub(super) async fn instruction_on_cancel_in_tx(
    conn: &mut sqlx::PgConnection,
    order_id: Uuid,
    partner_id: Uuid,
    now: OffsetDateTime,
    correlation_id: CorrelationId,
    context: &AuditContext,
) -> Result<InstructionOnCancel, E> {
    let Some(open) = repo::pending_attempt(&mut *conn, order_id)
        .await
        .map_err(dbe)?
    else {
        return Ok(InstructionOnCancel::Absent);
    };
    if instruction_blocks_cancel(open.expires_at, now) {
        return Ok(InstructionOnCancel::Active);
    }
    let reason = "instruction_expired";
    let mut store = AttemptStatusStore {
        conn: &mut *conn,
        attempt_id: open.id,
        order_id,
        actor_account_id: None,
        reason_code: Some(reason),
        correlation_id,
    };
    let step = status_flow::transition(&mut store, &AttemptRules, AttemptStatus::Expired)
        .await
        .map_err(status_error)?;
    Ok(InstructionOnCancel::LapsedClosed(Box::new(attempt_event(
        Actor::system(),
        context,
        Some(partner_id),
        open.id,
        step.version,
        Some(AttemptStatus::Pending),
        AttemptStatus::Expired,
        Some(reason),
    )?)))
}

/// Membatalkan instruksi lama di penyedia bila didukung (US-802 AC4 "bila penyedia mendukungnya"); best-effort.
pub(super) async fn cancel_at_gateway(gateway: &dyn PaymentGateway, reference: &str) {
    let Ok(r) = GatewayOrderRef::parse(reference) else {
        return;
    };
    match gateway.cancel_payment(&r).await {
        Ok(()) | Err(GatewayError::Unsupported) => {}
        Err(e) => tracing::warn!(error = e.as_str(), "patient_payment_cancel_failed"),
    }
}

/// Kiriman ulang dengan kunci yang sama: isian wajib sama (`3006`), lalu instruksi diambil ulang dari penyedia.
#[allow(clippy::too_many_arguments)] // satu use case kiriman ulang; semua argumen wajib
async fn replay(
    pool: &PgPool,
    clock: &dyn Clock,
    payments: &PatientPayments,
    context: &AuditContext,
    correlation_id: CorrelationId,
    partner_id: Uuid,
    input: &StartInput,
    row: AttemptRow,
) -> Result<StartedPayment, E> {
    let fee_id = ordering::price_lock_fee(pool, row.order_price_lock_id)
        .await
        .map_err(ordering_err)?;
    if row.payment_method_code != input.method_code
        || row.amount_idr != input.total_idr
        || fee_id != Some(input.payment_method_fee_id)
    {
        return Err(E::IdempotencyKeyReused);
    }
    issue_instruction(
        pool,
        clock,
        payments,
        context,
        correlation_id,
        partner_id,
        row,
    )
    .await
}

fn create_request(row: &AttemptRow) -> Result<CreatePayment, E> {
    let bad = |_| corrupt("attempt_row_invalid");
    Ok(CreatePayment {
        attempt_id: row.id,
        idempotency_key: row.idempotency_key,
        payment_ref: GatewayOrderRef::parse(&row.gateway_order_ref)
            .map_err(|_| corrupt("attempt_ref_invalid"))?,
        amount: Idr::new(row.amount_idr),
        method: PaymentMethodCode::parse(&row.payment_method_code).map_err(bad)?,
        due_minutes: DueMinutes::new(u32::try_from(row.due_minutes).unwrap_or(0)).map_err(bad)?,
        settlement: Vec::new(),
    })
}

/// Memanggil penyedia untuk percobaan `pending` (tanpa transaksi terbuka), lalu mencatat jawabannya.
async fn issue_instruction(
    pool: &PgPool,
    clock: &dyn Clock,
    payments: &PatientPayments,
    context: &AuditContext,
    correlation_id: CorrelationId,
    partner_id: Uuid,
    row: AttemptRow,
) -> Result<StartedPayment, E> {
    let now = clock.now();
    match effective(parse_status(&row.status)?, row.expires_at, now) {
        AttemptStatus::Pending => {}
        AttemptStatus::Succeeded => return Err(E::OrderNotPayable),
        AttemptStatus::Expired | AttemptStatus::Failed | AttemptStatus::Cancelled => {
            return Err(E::StatusConflict);
        }
    }
    let request = create_request(&row)?;
    match payments.gateway().create_payment(&request).await {
        Ok(created) => {
            record_session(
                pool,
                clock,
                context,
                partner_id,
                &row,
                &created.gateway_session_ref,
                created.expires_at,
            )
            .await?;
            let PaymentInstruction::RedirectUrl(url) = created.instruction;
            Ok(StartedPayment {
                attempt: view(&row, now)?,
                payment_url: url,
            })
        }
        Err(e) => {
            tracing::warn!(
                payment_attempt_id = %row.id,
                error = e.as_str(),
                "patient_payment_create_failed"
            );
            match e {
                GatewayError::Timeout => Err(E::UpstreamTimeout),
                GatewayError::Unavailable | GatewayError::InvalidResponse => {
                    Err(E::UpstreamBadGateway)
                }
                GatewayError::Rejected => {
                    close_attempt(
                        pool,
                        clock,
                        context.clone(),
                        correlation_id,
                        partner_id,
                        &row,
                        AttemptStatus::Failed,
                        "gateway_rejected",
                    )
                    .await?;
                    Err(E::UpstreamBadGateway)
                }
                GatewayError::InvalidRequest(_) | GatewayError::Unsupported => {
                    close_attempt(
                        pool,
                        clock,
                        context.clone(),
                        correlation_id,
                        partner_id,
                        &row,
                        AttemptStatus::Failed,
                        "gateway_request_invalid",
                    )
                    .await?;
                    Err(E::Internal("gateway_request_invalid"))
                }
            }
        }
    }
}

/// Mencatat referensi sesi penyedia sekali per percobaan dengan event E-08 `payment_instruction_issued`; jawaban ulang
/// (replay) tanpa efek.
async fn record_session(
    pool: &PgPool,
    clock: &dyn Clock,
    context: &AuditContext,
    partner_id: Uuid,
    row: &AttemptRow,
    session_ref: &str,
    gateway_expires_at: Option<OffsetDateTime>,
) -> Result<(), E> {
    let attempt_id = row.id;
    let session_ref = session_ref.to_owned();
    let context = context.clone();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let inserted =
                repo::insert_gateway_ref(&mut *conn, attempt_id, &session_ref, gateway_expires_at)
                    .await
                    .map_err(|e| Err(db(&e)))?;
            if !inserted {
                return Err(Ok(()));
            }
            let event = AuditEvent::new(
                EventCode::E08,
                Code::new("payment_instruction_issued")
                    .map_err(|_| Err(E::Internal("audit_action")))?,
                Actor::system(),
                ObjectRef::with_uuid(&ATTEMPT_POLICY, attempt_id),
            )
            .tenant(partner_id)
            .outcome(Outcome::success())
            .context(&context);
            Ok(((), vec![event]))
        })
    })
    .await;
    match result {
        Ok(()) | Err(AuditedTxError::Work(Ok(()))) => Ok(()),
        Err(AuditedTxError::Work(Err(e))) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(E::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(E::Database),
    }
}

/// Menutup percobaan oleh sistem (`failed`/`expired`). Status yang sudah berubah (dana masuk lebih dulu) tidak
/// dimundurkan.
#[allow(clippy::too_many_arguments)] // satu penutupan lengkap: konteks, korelasi, rekanan, percobaan, transisi
async fn close_attempt(
    pool: &PgPool,
    clock: &dyn Clock,
    context: AuditContext,
    correlation_id: CorrelationId,
    partner_id: Uuid,
    row: &AttemptRow,
    to: AttemptStatus,
    reason: &'static str,
) -> Result<bool, E> {
    let (attempt_id, order_id) = (row.id, row.patient_order_id);
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let mut store = AttemptStatusStore {
                conn: &mut *conn,
                attempt_id,
                order_id,
                actor_account_id: None,
                reason_code: Some(reason),
                correlation_id,
            };
            let step = match status_flow::transition(&mut store, &AttemptRules, to).await {
                Ok(s) => s,
                Err(status_flow::TransitionError::NotAllowed { .. }) => return Err(Ok(false)),
                Err(e) => return Err(Err(status_error(e))),
            };
            let event = attempt_event(
                Actor::system(),
                &context,
                Some(partner_id),
                attempt_id,
                step.version,
                step.from,
                to,
                Some(reason),
            )
            .map_err(Err)?;
            Ok((true, vec![event]))
        })
    })
    .await;
    match result {
        Ok(b) => Ok(b),
        Err(AuditedTxError::Work(Ok(b))) => Ok(b),
        Err(AuditedTxError::Work(Err(e))) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(E::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(E::Database),
    }
}

/// Cek status percobaan `row` ke penyedia (ADR-015 butir 4); gagal/dibatalkan → `failed` alasan `gateway_failed`,
/// kedaluwarsa → `expired` alasan `gateway_expired`, supaya pasien dapat memilih metode lain (US-802 AC4). Dibayar
/// tidak pernah ditetapkan di sini. Penyedia tidak terjangkau = `4001`/`4002`, percobaan tetap `pending`.
pub(super) async fn settle_from_status(
    pool: &PgPool,
    clock: &dyn Clock,
    payments: &PatientPayments,
    context: AuditContext,
    correlation_id: CorrelationId,
    partner_id: Uuid,
    row: &AttemptRow,
) -> Result<bool, E> {
    let reference =
        GatewayOrderRef::parse(&row.gateway_order_ref).map_err(|_| corrupt("gateway_order_ref"))?;
    let report = match payments.gateway().payment_status(&reference).await {
        Ok(r) => r,
        Err(GatewayError::Timeout) => return Err(E::UpstreamTimeout),
        Err(e) => {
            tracing::warn!(
                payment_attempt_id = %row.id,
                error = e.as_str(),
                "patient_payment_status_check_failed"
            );
            return Err(E::UpstreamBadGateway);
        }
    };
    let (to, reason) = match report.status {
        GatewayPaymentStatus::Failed | GatewayPaymentStatus::Cancelled => {
            (AttemptStatus::Failed, "gateway_failed")
        }
        GatewayPaymentStatus::Expired => (AttemptStatus::Expired, "gateway_expired"),
        _ => return Ok(false),
    };
    close_attempt(
        pool,
        clock,
        context,
        correlation_id,
        partner_id,
        row,
        to,
        reason,
    )
    .await
}

// ---------------------------------------------------------------- halaman bayar simulasi (KEPUTUSAN-1773/1797)

/// Percobaan simulasi milik pemanggil; selain itu `404` (KU-03).
async fn owned_simulation(
    pool: &PgPool,
    principal: &Principal,
    raw_ref: &str,
) -> Result<(GatewayOrderRef, AttemptRow, PayableRegistration), E> {
    let reference = GatewayOrderRef::parse(raw_ref).map_err(|_| E::NotFound)?;
    let row = {
        let mut conn = pool.acquire().await.map_err(dbe)?;
        repo::attempt_by_ref(&mut conn, reference.as_str())
            .await
            .map_err(dbe)?
    }
    // Percobaan DOKU sungguhan tidak pernah dapat "dibayar" lewat halaman tiruan.
    .filter(|a| a.gateway_provider == SIMULATION_PROVIDER)
    .ok_or(E::NotFound)?;
    let reg = ordering::payable_order_any(pool, principal.account_id(), row.patient_order_id)
        .await
        .map_err(ordering_err)?;
    Ok((reference, row, reg))
}

fn simulation_of(payments: Option<&PatientPayments>) -> Result<&PatientPayments, E> {
    payments
        .filter(|p| p.simulation().is_some())
        .ok_or(E::NotFound)
}

/// Rincian halaman bayar simulasi untuk referensi `PP-` milik pemanggil.
pub(super) async fn simulation_view(
    pool: &PgPool,
    clock: &dyn Clock,
    payments: Option<&PatientPayments>,
    principal: &Principal,
    raw_ref: &str,
) -> Result<SimulationView, E> {
    simulation_of(payments)?;
    let (_, row, reg) = owned_simulation(pool, principal, raw_ref).await?;
    Ok(SimulationView {
        gateway_order_ref: row.gateway_order_ref.clone(),
        order_id: reg.order_id,
        order_number: reg.order_number,
        attempt: view(&row, clock.now())?,
    })
}

/// Menjalankan hasil pembayaran pilihan pengguna demo lewat jalur notifikasi dan cek status yang sama dengan DOKU asli.
/// Hanya untuk percobaan `pending` yang belum lewat masa berlaku; selain itu `409` `3210`. `outcome` berisi hasil
/// pembacaan isian; galatnya dikembalikan setelah kepemilikan diperiksa.
pub(super) async fn simulate(
    pool: &PgPool,
    clock: &dyn Clock,
    payments: Option<&PatientPayments>,
    principal: &Principal,
    raw_ref: &str,
    outcome: Result<SimulatedOutcome, E>,
) -> Result<SimulationView, E> {
    let payments = simulation_of(payments)?;
    let sim = payments.simulation().ok_or(E::NotFound)?;
    let (reference, row, reg) = owned_simulation(pool, principal, raw_ref).await?;
    let outcome = outcome?;
    if effective(parse_status(&row.status)?, row.expires_at, clock.now()) != AttemptStatus::Pending
    {
        return Err(E::OrderNotPayable);
    }
    let ingested = sim
        .notify(clock, &reference, Idr::new(row.amount_idr), outcome)
        .await
        .map_err(|_| E::Database)?;
    match outcome {
        SimulatedOutcome::Paid => {
            match payments.processor().process(ingested.notification_id).await {
                ProcessOutcome::Delivered {
                    outcome: SinkOutcome::Applied | SinkOutcome::AlreadyApplied,
                    ..
                } => {}
                ProcessOutcome::RetryLater(_) => return Err(E::Database),
                _ => return Err(E::Internal("simulation_not_applied")),
            }
        }
        SimulatedOutcome::Failed | SimulatedOutcome::Expired => {
            settle_from_status(
                pool,
                clock,
                payments,
                patient_context(principal, SIMULATION_ROUTE)?,
                principal.correlation_id(),
                reg.partner_id,
                &row,
            )
            .await?;
        }
    }
    simulation_view(pool, clock, Some(payments), principal, raw_ref).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{date, datetime};

    // trace: US-802 AC4 (instruksi tidak melewati PB-07; PB-07 habis = tidak dapat dibayar)
    #[test]
    fn instruction_minutes_stay_within_the_slot_hold() {
        let now = datetime!(2027-03-10 10:00 UTC);
        assert_eq!(
            instruction_minutes(now, Some(datetime!(2027-03-10 10:15:30 UTC)), 60),
            Some(15)
        );
        assert_eq!(
            instruction_minutes(now, Some(datetime!(2027-03-10 12:00 UTC)), 60),
            Some(60)
        );
        assert_eq!(
            instruction_minutes(now, Some(datetime!(2027-03-10 10:00:59 UTC)), 60),
            None
        );
        assert_eq!(
            instruction_minutes(now, Some(datetime!(2027-03-10 09:00 UTC)), 60),
            None
        );
        assert_eq!(instruction_minutes(now, None, 60), None);
    }

    #[test]
    fn attempt_ref_matches_the_database_format() {
        let r = attempt_ref(date!(2027 - 03 - 01), [0, 1, 31, 0, 31, 17]);
        assert_eq!(r, "PP-270301-01Z0ZH");
        assert!(GatewayOrderRef::parse(&r).is_ok());
    }

    #[test]
    fn pending_attempts_past_expiry_read_as_expired() {
        let now = datetime!(2027-03-10 10:00 UTC);
        assert_eq!(
            effective(AttemptStatus::Pending, now, now),
            AttemptStatus::Expired
        );
        assert_eq!(
            effective(AttemptStatus::Pending, datetime!(2027-03-10 10:01 UTC), now),
            AttemptStatus::Pending
        );
        assert_eq!(
            effective(
                AttemptStatus::Succeeded,
                datetime!(2027-03-10 09:00 UTC),
                now
            ),
            AttemptStatus::Succeeded
        );
    }

    // trace: ADR-009 butir 7 (daftar izin audit percobaan tanpa referensi DOKU dan URL)
    #[test]
    fn attempt_policy_is_valid_and_excludes_gateway_secrets() {
        assert!(ATTEMPT_POLICY.validate().is_ok());
        let names: Vec<&str> = ATTEMPT_POLICY.fields().iter().map(|f| f.name()).collect();
        for banned in [
            "gateway_order_ref",
            "gateway_session_ref",
            "payment_url",
            "gateway_transaction_ref",
        ] {
            assert!(!names.contains(&banned), "{banned}");
        }
    }
}
