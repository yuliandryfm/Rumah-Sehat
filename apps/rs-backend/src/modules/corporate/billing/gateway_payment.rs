//! Pembayaran invoice korporat oleh HR lewat payment gateway (CR-057 Paket 3; US-1921; ADR-036 butir 1, 2, 4, 5, 6).
//! Modul kritis T1 (pembayaran, isolasi tenant).
//!
//! - [`options`]: metode yang ditawarkan untuk satu invoice beserta biaya dan nominal yang dihitung server dari tarif
//!   berlaku (Paket 1C, `payment::api::corporate_method_fees_at` pada jam database), serta percobaan terakhir (status
//!   kedaluwarsa diturunkan saat dibaca).
//! - [`start`]: membuat percobaan dengan kunci idempotensi dari klien (UUID, juga `Request-Id` DOKU). Gagal-tertutup
//!   (US-1921 AC8, ADR-036 butir 2): tanpa layanan pembayaran, rekening settlement klinik Aktif, perjanjian korporat
//!   berlaku, atau tarif berlaku → metode tidak ditawarkan / `3151`; non-QRIS tanpa perlakuan PPN biaya layanan
//!   pembayaran tidak ditawarkan (ADR-036 butir 4, TD-646); bagian klinik yang tidak muat → `3150`.
//!   Urutan: (1) pemeriksaan dan kutipan di luar transaksi; (2) satu transaksi teraudit mengunci proyeksi invoice lalu
//!   pesanan (`FOR UPDATE`, urutan sama dengan pembatalan dan pelunasan), menandai percobaan aktif yang sudah habis
//!   masa berlakunya sebagai kedaluwarsa, lalu mencatat percobaan `created` beserta baris split `FIX` (ADR-015 butir 5:
//!   dicatat sebelum penyedia dipanggil); (3) DOKU dipanggil tanpa transaksi terbuka (KEPUTUSAN-125); (4) transaksi
//!   teraudit kedua mencatat referensi sesi dan status `instruction_issued`, atau `failed` bila DOKU menolak (4xx).
//!   DOKU tidak terjangkau atau 5xx: percobaan tetap `created` dan dijawab `4001`/`4002`; kiriman ulang dengan kunci
//!   yang sama memakai `Request-Id` yang sama sehingga DOKU tidak membuat instruksi kedua (replay).
//!   Ganti metode (owner 2026-12-18, menggantikan larangan US-1921 AC6; pola US-802 AC4 pasien): selama invoice belum
//!   dibayar, HR dapat membuat percobaan baru walau instruksi sebelumnya masih berlaku, asalkan permintaan menyebut
//!   percobaan aktif yang hendak diganti (`replaces_attempt_id`). Percobaan itu ditutup `cancelled` alasan
//!   `method_switched` (pelaku HR) di transaksi yang sama dengan percobaan baru; tanpa rujukan itu, atau bila percobaan
//!   aktif bukan yang dirujuk (tab lain sudah menggantinya), ditolak `3152` tanpa efek. Sesudah transaksi, instruksi
//!   lama dibatalkan di penyedia bila didukung (best-effort; DOKU Checkout tidak mendukung). Dana yang tetap dibayarkan
//!   ke instruksi lama melunasi invoice yang belum dibayar dan menutup instruksi pengganti (owner 2026-12-18 jawaban B,
//!   TD-756(d)); bila invoice sudah Lunas, dana itu dicatat untuk Keuangan ([`super::gateway_payment_sink`]).
//! - [`resume`]: mengambil ulang tautan halaman pembayaran percobaan aktif dengan kunci tersimpan (URL tidak disimpan).
//!
//! Lunas tidak pernah lahir di sini: hanya penerima kanal korporat ([`super::gateway_payment_sink`]) setelah
//! notifikasi sah dan cek status DOKU cocok (US-1922 AC1).

use super::domain::InvoiceStatus;
use super::gateway_payment_config::CorporatePayments;
use super::gateway_payment_domain::{
    AttemptRules, AttemptStatus, SplitPlan, attempt_ref, expires_at, instruction_minutes,
    split_plan,
};
use super::gateway_payment_repo::{
    self as repo, ATTEMPT_ACTIVE_UNIQUE, ATTEMPT_BEFORE_DUE, ATTEMPT_INVOICE_OPEN,
    ATTEMPT_KEY_UNIQUE, ATTEMPT_NO_ALLOCATIONS, ATTEMPT_REF_UNIQUE, AttemptActor, AttemptRepoError,
    AttemptRow, AttemptStatusStore, NewAttempt, NewSplitLine, PayableInvoice, SPLIT_ACTIVE_ACCOUNT,
};
use super::payment_repo::is_lock_conflict;
use super::read;
use crate::modules::catalog::api::{self as catalog, SettlementAccount};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::order::domain::CorporateOrderStatus;
use crate::modules::payment::api::{
    self as payment_api, CorporateMethodCharge, CreatePayment, CreatedPayment, DueMinutes,
    GatewayError, GatewayOrderRef, GatewayPaymentStatus, PaymentInstruction, PaymentMethodCode,
    QRIS_METHOD_CODE, SettlementInstruction, corporate_charges, corporate_method_fees_at,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::CorporateScope;
use foundation::{Clock, CorrelationId, Idr, Sensitive, Uuid, new_id};
use sqlx::{Connection, PgPool};
use time::OffsetDateTime;

/// Pola rute (security log; bukan URL berisi ID).
pub(super) const OPTIONS_ROUTE: &str = "/v1/corporate/invoices/{b2b_invoice_id}/payment-options";
pub(super) const ATTEMPTS_ROUTE: &str = "/v1/corporate/invoices/{b2b_invoice_id}/payment-attempts";
pub(super) const RESUME_ROUTE: &str =
    "/v1/corporate/invoices/{b2b_invoice_id}/payment-instruction-resumes";

/// Percobaan referensi `KP-` saat bentrok (pola nomor invoice, skema fisik §8).
const REF_ATTEMPTS: usize = 5;

/// Kebijakan audit percobaan pembayaran (ADR-009 butir 7). Tanpa ID settlement, URL halaman pembayaran, referensi DOKU,
/// dan ID transaksi penyedia.
pub(in crate::modules::corporate) static ATTEMPT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "b2b_payment_attempt",
    &[
        FieldRule::value("status"),
        FieldRule::value("b2b_invoice_id"),
        FieldRule::value("method_code"),
        FieldRule::value("invoice_amount_idr"),
        FieldRule::value("fee_idr"),
        FieldRule::value("amount_idr"),
        FieldRule::value("reason_code"),
        FieldRule::value("assessment"),
        // US-1924 AC2: `notification` atau `status_check` (dana yang ditemukan rekonsiliasi tanpa notifikasi).
        FieldRule::value("confirmation_source"),
    ],
);

/// Satu metode yang ditawarkan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MethodOption {
    pub(super) fee_id: Uuid,
    pub(super) method_code: String,
    pub(super) display_name: String,
    pub(super) fee_idr: i64,
    pub(super) amount_idr: i64,
}

/// Percobaan untuk HR (tanpa referensi DOKU, ID settlement, dan bagian klinik).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AttemptView {
    pub(super) id: Uuid,
    pub(super) method_code: String,
    /// Nama tampilan tarif terkunci percobaan ini (TD-1821): tetap benar walau metode tidak lagi ditawarkan.
    pub(super) method_display_name: String,
    pub(super) invoice_amount_idr: i64,
    pub(super) fee_idr: i64,
    pub(super) amount_idr: i64,
    /// Status efektif: percobaan aktif yang lewat masa berlaku tampil `expired`.
    pub(super) status: AttemptStatus,
    pub(super) created_at: OffsetDateTime,
    pub(super) expires_at: OffsetDateTime,
}

/// Pilihan pembayaran satu invoice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PaymentOptions {
    pub(super) invoice_id: Uuid,
    pub(super) invoice_amount_idr: i64,
    /// Invoice Terbit, belum jatuh tempo, pesanannya Menunggu pembayaran.
    pub(super) payable: bool,
    /// Metode yang dapat dipilih sekarang (kosong = belum dapat dibayar lewat payment gateway).
    pub(super) methods: Vec<MethodOption>,
    /// Percobaan terakhir.
    pub(super) attempt: Option<AttemptView>,
}

/// Isian pembuatan percobaan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StartInput {
    pub(super) idempotency_key: Uuid,
    pub(super) method_code: String,
    /// Tarif yang dilihat HR (US-1921 AC9: tarif berbeda = `3155`).
    pub(super) payment_method_fee_id: Uuid,
    /// Biaya yang dilihat HR.
    pub(super) fee_idr: i64,
    /// Percobaan aktif yang diganti (ganti metode). `None` = tidak mengganti: instruksi aktif yang masih berlaku = `3152`.
    pub(super) replaces_attempt_id: Option<Uuid>,
}

/// Percobaan dengan tautan halaman pembayaran DOKU.
#[derive(Debug)]
pub(super) struct StartedPayment {
    pub(super) attempt: AttemptView,
    pub(super) redirect_url: Sensitive<String>,
}

pub(super) fn db(e: sqlx::Error) -> CorporateError {
    // Pesan sqlx dapat memuat isi baris; tidak diteruskan (TD-03). Konflik kunci aman diulang: `3005`.
    if is_lock_conflict(&e) {
        return CorporateError::StatusConflict;
    }
    CorporateError::Database
}

fn constraint(e: &sqlx::Error) -> Option<&str> {
    e.as_database_error().and_then(|d| d.constraint())
}

pub(super) fn corrupt(what: &'static str) -> CorporateError {
    CorporateError::Internal(what)
}

pub(super) fn parse_status(s: &str) -> Result<AttemptStatus, CorporateError> {
    AttemptStatus::parse(s).ok_or_else(|| corrupt("attempt_status"))
}

pub(super) fn effective(
    status: AttemptStatus,
    expires: OffsetDateTime,
    now: OffsetDateTime,
) -> AttemptStatus {
    if status.is_open() && expires <= now {
        AttemptStatus::Expired
    } else {
        status
    }
}

/// Nama metode dari tarif terkunci percobaan lewat api modul pembayaran (pemilik `payment_method_fee`); FK menjamin ada.
/// Pemanggil sudah memastikan percobaan milik perusahaan pemanggil.
pub(super) async fn locked_name(pool: &PgPool, r: &AttemptRow) -> Result<String, CorporateError> {
    let mut conn = pool.acquire().await.map_err(db)?;
    payment_api::locked_method_display_name(&mut conn, r.payment_method_fee_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::Internal("locked_fee_missing"))
}

pub(super) fn view(
    r: &AttemptRow,
    method_display_name: String,
    now: OffsetDateTime,
) -> Result<AttemptView, CorporateError> {
    Ok(AttemptView {
        id: r.id,
        method_code: r.method_code.clone(),
        method_display_name,
        invoice_amount_idr: r.invoice_amount_idr,
        fee_idr: r.fee_idr,
        amount_idr: r.amount_idr,
        status: effective(parse_status(&r.status)?, r.expires_at, now),
        created_at: r.created_at,
        expires_at: r.expires_at,
    })
}

/// Invoice dapat dibayar sekarang; menghasilkan masa berlaku instruksi dalam menit (US-1921 AC4).
fn payable_minutes(
    inv: &PayableInvoice,
    now: OffsetDateTime,
    max_minutes: u32,
) -> Result<u32, CorporateError> {
    let status = InvoiceStatus::parse(&inv.status).ok_or_else(|| corrupt("invoice_status"))?;
    let order =
        CorporateOrderStatus::parse(&inv.order_status).ok_or_else(|| corrupt("order_status"))?;
    if status != InvoiceStatus::Issued
        || order != CorporateOrderStatus::AwaitingPayment
        || inv.replaced
        || inv.company_deleted
        || inv.captured
        || inv.manual_allocation
    {
        return Err(CorporateError::InvoiceNotPayable);
    }
    instruction_minutes(now, inv.due_date, max_minutes).ok_or(CorporateError::InvoiceNotPayable)
}

/// Metode yang sah untuk invoice ini beserta rencana nominal dan rekening settlement klinik.
struct Offer {
    charge: CorporateMethodCharge,
    plan: SplitPlan,
}

struct Offers {
    settlement: Option<SettlementAccount>,
    offers: Vec<Offer>,
}

/// Biaya setiap metode bertarif berlaku (jam database) untuk total invoice (Paket 1C). Tarif tidak sah dilewati di
/// `corporate_charges`; galat lain = tidak ada metode (gagal-tertutup, dicatat).
async fn charges(
    pool: &PgPool,
    invoice_total: Idr,
) -> Result<Vec<CorporateMethodCharge>, CorporateError> {
    let mut conn = pool.acquire().await.map_err(db)?;
    let at = repo::db_now(&mut conn).await.map_err(db)?;
    let fees = corporate_method_fees_at(&mut conn, at)
        .await
        .map_err(|_| CorporateError::Database)?;
    match corporate_charges(&fees, invoice_total) {
        Ok(c) => Ok(c),
        Err(_) => {
            tracing::error!("corporate_payment_charges_failed");
            Ok(Vec::new())
        }
    }
}

/// Kutipan dan penjaga split (lihat dokumentasi modul). Rekanan yang belum siap = tanpa metode (log tanpa PII).
async fn offers(pool: &PgPool, inv: &PayableInvoice) -> Result<Offers, CorporateError> {
    let target = {
        let mut conn = pool.acquire().await.map_err(db)?;
        catalog::corporate_payment_target(&mut conn, inv.partner_id)
            .await
            .map_err(|_| CorporateError::Database)?
    };
    let settlement = match target.settlement {
        Some(s) if target.agreement_in_effect => s,
        _ => {
            tracing::warn!(
                partner_id = %inv.partner_id,
                b2b_invoice_id = %inv.id,
                settlement_ready = target.settlement.is_some(),
                agreement_in_effect = target.agreement_in_effect,
                "corporate_payment_partner_not_ready"
            );
            return Ok(Offers {
                settlement: None,
                offers: Vec::new(),
            });
        }
    };
    let total = Idr::new(inv.total_idr);
    let mut out = Vec::new();
    for charge in charges(pool, total).await? {
        let qris = charge.method_code == QRIS_METHOD_CODE;
        // ADR-036 butir 4 (TD-646): tanpa perlakuan PPN biaya layanan pembayaran, metode non-QRIS tidak ditawarkan.
        if !qris && !target.payment_fee_tax_set {
            tracing::warn!(
                method = %charge.method_code,
                "corporate_payment_fee_tax_treatment_missing"
            );
            continue;
        }
        if PaymentMethodCode::parse(&charge.method_code).is_err() {
            tracing::error!(method = %charge.method_code, "corporate_payment_method_code_invalid");
            continue;
        }
        match split_plan(
            &charge,
            total,
            Idr::new(inv.partner_subtotal_idr),
            Idr::new(inv.partner_tax_idr),
        ) {
            Ok(plan) => {
                if SettlementInstruction::fix(&settlement.settlement_ref, plan.clinic_share)
                    .is_err()
                {
                    tracing::error!(
                        partner_id = %inv.partner_id,
                        "corporate_payment_settlement_ref_unusable"
                    );
                    return Ok(Offers {
                        settlement: None,
                        offers: Vec::new(),
                    });
                }
                out.push(Offer { charge, plan });
            }
            Err(r) => tracing::warn!(
                b2b_invoice_id = %inv.id,
                method = %charge.method_code,
                reason = r.as_str(),
                "corporate_payment_method_refused"
            ),
        }
    }
    Ok(Offers {
        settlement: Some(settlement),
        offers: out,
    })
}

/// Pilihan pembayaran invoice perusahaan pemanggil (ID atau nomor).
pub(super) async fn options(
    pool: &PgPool,
    clock: &dyn Clock,
    payments: Option<&CorporatePayments>,
    scope: &CorporateScope,
    raw: &str,
) -> Result<PaymentOptions, CorporateError> {
    let (id, client_id) = read::resolve(pool, scope, raw, OPTIONS_ROUTE).await?;
    let inv = repo::payable_invoice(pool, client_id, id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)?;
    let now = clock.now();
    let attempt = match repo::latest_attempt(pool, client_id, id)
        .await
        .map_err(db)?
    {
        Some(r) => Some(view(&r, locked_name(pool, &r).await?, now)?),
        None => None,
    };
    let max = payments.map_or(1, CorporatePayments::max_instruction_minutes);
    let payable = payable_minutes(&inv, now, max).is_ok();
    let methods = match payments {
        Some(_) if payable => offers(pool, &inv)
            .await?
            .offers
            .into_iter()
            .map(|o| MethodOption {
                fee_id: o.charge.fee_id,
                method_code: o.charge.method_code,
                display_name: o.charge.display_name,
                fee_idr: o.plan.fee.get(),
                amount_idr: o.plan.amount.get(),
            })
            .collect(),
        _ => Vec::new(),
    };
    Ok(PaymentOptions {
        invoice_id: id,
        invoice_amount_idr: inv.total_idr,
        payable,
        methods,
        attempt,
    })
}

fn hr_actor(scope: &CorporateScope) -> Result<Actor, CorporateError> {
    let principal = scope.principal();
    let code = |v: &str| Code::new(v).map_err(|_| CorporateError::Internal("actor"));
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

pub(super) fn hr_context(
    scope: &CorporateScope,
    route: &'static str,
) -> Result<AuditContext, CorporateError> {
    let ip = scope.principal().client_ip().ok_or_else(|| {
        tracing::error!(route = route, "client_ip_missing");
        CorporateError::Internal("client_ip_missing")
    })?;
    Ok(AuditContext::new(
        scope.principal().correlation_id(),
        Source::component(SourceComponent::CorporatePortal).ip(ip),
    ))
}

pub(super) fn code_value(v: &str) -> Result<Value, CorporateError> {
    Value::code(v).map_err(|_| CorporateError::Internal("audit_value"))
}

fn idr_value(v: i64) -> Result<Value, CorporateError> {
    Ok(Value::Idr(Idr::new(v)))
}

/// Event E-08 perubahan status percobaan.
#[allow(clippy::too_many_arguments)] // satu event lengkap: pelaku, konteks, tenant, objek, versi, transisi, alasan
pub(super) fn attempt_event(
    actor: Actor,
    context: &AuditContext,
    client_id: Uuid,
    attempt_id: Uuid,
    version: i32,
    from: Option<AttemptStatus>,
    to: AttemptStatus,
    reason: Option<&'static str>,
) -> Result<AuditEvent, CorporateError> {
    let action = Code::new(match to {
        AttemptStatus::Created => "b2b_payment_attempt_created",
        AttemptStatus::InstructionIssued => "b2b_payment_instruction_issued",
        AttemptStatus::Captured => "b2b_payment_attempt_captured",
        AttemptStatus::Expired => "b2b_payment_attempt_expired",
        AttemptStatus::Failed => "b2b_payment_attempt_failed",
        AttemptStatus::Cancelled => "b2b_payment_attempt_cancelled",
    })
    .map_err(|_| CorporateError::Internal("audit_action"))?;
    let mut e = AuditEvent::new(
        EventCode::E08,
        action,
        actor,
        ObjectRef::with_uuid(&ATTEMPT_POLICY, attempt_id).version(version),
    )
    .tenant(client_id)
    .outcome(Outcome::success())
    .context(context)
    .change(FieldChange::new(
        "status",
        from.map(|f| code_value(f.as_str())).transpose()?,
        Some(code_value(to.as_str())?),
    ));
    if let Some(r) = reason {
        e = e.change(FieldChange::new("reason_code", None, Some(code_value(r)?)));
    }
    Ok(e)
}

/// Galat di dalam transaksi pembuatan.
enum StartFail {
    Corporate(CorporateError),
    /// Kunci idempotensi sudah dipakai transaksi lain yang menang bersaing: diperlakukan sebagai kiriman ulang.
    KeyTaken,
}

impl From<CorporateError> for StartFail {
    fn from(e: CorporateError) -> Self {
        Self::Corporate(e)
    }
}

fn insert_error(e: &sqlx::Error) -> StartFail {
    match constraint(e) {
        Some(ATTEMPT_KEY_UNIQUE) => StartFail::KeyTaken,
        Some(ATTEMPT_ACTIVE_UNIQUE) => CorporateError::PaymentInstructionActive.into(),
        Some(ATTEMPT_INVOICE_OPEN | ATTEMPT_BEFORE_DUE | ATTEMPT_NO_ALLOCATIONS) => {
            CorporateError::InvoiceNotPayable.into()
        }
        Some(SPLIT_ACTIVE_ACCOUNT) => CorporateError::PaymentNotReady.into(),
        _ if is_lock_conflict(e) => CorporateError::StatusConflict.into(),
        _ => CorporateError::Database.into(),
    }
}

fn status_error(
    e: status_flow::TransitionError<AttemptStatus, AttemptRepoError>,
) -> CorporateError {
    use status_flow::TransitionError as T;
    match e {
        T::NotAllowed { .. } | T::Contended => CorporateError::StatusConflict,
        T::ProjectionMismatch => {
            tracing::error!("b2b_payment_attempt_projection_mismatch");
            CorporateError::Internal("status_projection_mismatch")
        }
        T::Store(AttemptRepoError::NotFound | AttemptRepoError::Corrupt) | T::VersionOverflow => {
            corrupt("attempt_corrupt")
        }
        T::Store(AttemptRepoError::Database) => CorporateError::Database,
    }
}

/// Membuat (atau mengirim ulang) percobaan pembayaran untuk invoice perusahaan pemanggil. Lihat dokumentasi modul.
pub(super) async fn start(
    pool: &PgPool,
    clock: &dyn Clock,
    payments: Option<&CorporatePayments>,
    scope: &CorporateScope,
    raw: &str,
    input: Result<StartInput, CorporateError>,
) -> Result<StartedPayment, CorporateError> {
    // Kepemilikan diperiksa sebelum isian dinilai: invoice perusahaan lain selalu `404` (ADR-028, harness H-18).
    let (invoice_id, client_id) = read::resolve(pool, scope, raw, ATTEMPTS_ROUTE).await?;
    let input = input?;
    let payments = payments.ok_or(CorporateError::PaymentNotReady)?;
    let actor = hr_actor(scope)?;
    let context = hr_context(scope, ATTEMPTS_ROUTE)?;
    if let Some(existing) = repo::attempt_by_key(pool, input.idempotency_key)
        .await
        .map_err(db)?
    {
        return replay(
            pool,
            clock,
            payments,
            scope.principal().correlation_id(),
            &actor,
            &context,
            client_id,
            invoice_id,
            &input,
            existing,
        )
        .await;
    }
    let inv = repo::payable_invoice(pool, client_id, invoice_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)?;
    payable_minutes(&inv, clock.now(), payments.max_instruction_minutes())?;
    let Offers { settlement, offers } = offers(pool, &inv).await?;
    let settlement = settlement.ok_or(CorporateError::PaymentNotReady)?;
    let offer = offers
        .into_iter()
        .find(|o| o.charge.method_code == input.method_code)
        .ok_or(CorporateError::PaymentMethodUnavailable)?;
    if offer.charge.fee_id != input.payment_method_fee_id || offer.plan.fee.get() != input.fee_idr {
        return Err(CorporateError::PaymentFeeChanged);
    }
    let account_id = scope.account_id();
    let correlation_id = scope.principal().correlation_id();
    let max = payments.max_instruction_minutes();
    let provider = payments.gateway().provider();
    let now = clock.now();
    let (tx_actor, tx_context) = (actor.clone(), context.clone());
    let key = input.idempotency_key;
    let replaces = input.replaces_attempt_id;
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let locked = repo::lock_payable_invoice(&mut *conn, client_id, invoice_id)
                .await
                .map_err(db)?
                .ok_or(CorporateError::NotFound)?;
            // Klik ganda serentak dengan kunci sama: pemenang kunci invoice sudah menulis percobaan; yang kalah menjadi
            // kiriman ulang (jawaban sama), bukan `3152`.
            if repo::attempt_by_key(&mut *conn, key)
                .await
                .map_err(db)?
                .is_some()
            {
                return Err(StartFail::KeyTaken);
            }
            // Harga terkunci tidak berubah; total berbeda dari kutipan berarti data rusak.
            if locked.total_idr != inv.total_idr
                || locked.partner_subtotal_idr != inv.partner_subtotal_idr
                || locked.partner_tax_idr != inv.partner_tax_idr
            {
                return Err(CorporateError::StatusConflict.into());
            }
            let minutes = payable_minutes(&locked, now, max)?;
            let mut events = Vec::new();
            let mut superseded = None;
            if let Some(open) = repo::open_attempt(&mut *conn, invoice_id)
                .await
                .map_err(db)?
            {
                // Ganti metode hanya atas percobaan aktif yang dilihat HR; selain itu instruksi aktif dipertahankan.
                let (to, reason, store_actor) = if open.expires_at <= now {
                    (
                        AttemptStatus::Expired,
                        "instruction_expired",
                        AttemptActor::System,
                    )
                } else if replaces == Some(open.id) {
                    (
                        AttemptStatus::Cancelled,
                        "method_switched",
                        AttemptActor::CorporateAdmin(account_id),
                    )
                } else {
                    return Err(CorporateError::PaymentInstructionActive.into());
                };
                let from = parse_status(&open.status)?;
                let mut store = AttemptStatusStore {
                    conn: &mut *conn,
                    attempt_id: open.id,
                    invoice_id,
                    client_id,
                    actor: store_actor,
                    reason_code: Some(reason),
                    correlation_id,
                };
                let step = status_flow::transition(&mut store, &AttemptRules, to)
                    .await
                    .map_err(status_error)?;
                events.push(attempt_event(
                    tx_actor.clone(),
                    &tx_context,
                    client_id,
                    open.id,
                    step.version,
                    Some(from),
                    to,
                    Some(reason),
                )?);
                if to == AttemptStatus::Cancelled {
                    superseded = Some(open.gateway_order_ref);
                }
            }
            let date = repo::db_date_wib(&mut *conn).await.map_err(db)?;
            let attempt_id = new_id();
            let due_minutes = i32::try_from(minutes).map_err(|_| corrupt("due_minutes"))?;
            let expires = expires_at(now, minutes);
            let mut inserted = None;
            for _ in 0..REF_ATTEMPTS {
                let mut random = [0u8; 6];
                crypto::fill_random(&mut random).map_err(|_| corrupt("attempt_rng"))?;
                let reference = attempt_ref(date, random);
                let mut sp = conn.begin().await.map_err(db)?;
                let r = repo::insert_attempt(
                    &mut sp,
                    &NewAttempt {
                        id: attempt_id,
                        created_by: account_id,
                        invoice_id,
                        client_id,
                        idempotency_key: key,
                        provider,
                        gateway_order_ref: &reference,
                        method_code: &offer.charge.method_code,
                        fee_id: offer.charge.fee_id,
                        invoice_amount_idr: offer.plan.invoice_amount.get(),
                        fee_idr: offer.plan.fee.get(),
                        amount_idr: offer.plan.amount.get(),
                        qris_mdr_idr: offer.plan.qris_mdr.get(),
                        due_minutes,
                        expires_at: expires,
                    },
                )
                .await;
                match r {
                    Ok(()) => {
                        sp.commit().await.map_err(db)?;
                        inserted = Some(reference);
                        break;
                    }
                    Err(e) if constraint(&e) == Some(ATTEMPT_REF_UNIQUE) => {
                        sp.rollback().await.map_err(db)?;
                    }
                    Err(e) => return Err(insert_error(&e)),
                }
            }
            if inserted.is_none() {
                return Err(corrupt("attempt_ref_exhausted").into());
            }
            repo::insert_split_line(
                &mut *conn,
                &NewSplitLine {
                    attempt_id,
                    attempt_amount_idr: offer.plan.amount.get(),
                    partner_id: inv.partner_id,
                    account_id: settlement.account_id,
                    settlement_ref: &settlement.settlement_ref,
                    value_idr: offer.plan.clinic_share.get(),
                },
            )
            .await
            .map_err(|e| insert_error(&e))?;
            let mut store = AttemptStatusStore {
                conn: &mut *conn,
                attempt_id,
                invoice_id,
                client_id,
                actor: AttemptActor::CorporateAdmin(account_id),
                reason_code: None,
                correlation_id,
            };
            let step = status_flow::transition(&mut store, &AttemptRules, AttemptStatus::Created)
                .await
                .map_err(|e| match e {
                    status_flow::TransitionError::Store(AttemptRepoError::Database) => {
                        StartFail::Corporate(CorporateError::PaymentInstructionActive)
                    }
                    other => StartFail::Corporate(status_error(other)),
                })?;
            events.push(
                attempt_event(
                    tx_actor,
                    &tx_context,
                    client_id,
                    attempt_id,
                    step.version,
                    None,
                    AttemptStatus::Created,
                    None,
                )?
                .change(FieldChange::new(
                    "b2b_invoice_id",
                    None,
                    Some(Value::Uuid(invoice_id)),
                ))
                .change(FieldChange::new(
                    "method_code",
                    None,
                    Some(code_value(&offer.charge.method_code.to_ascii_lowercase())?),
                ))
                .change(FieldChange::new(
                    "invoice_amount_idr",
                    None,
                    Some(idr_value(offer.plan.invoice_amount.get())?),
                ))
                .change(FieldChange::new(
                    "fee_idr",
                    None,
                    Some(idr_value(offer.plan.fee.get())?),
                ))
                .change(FieldChange::new(
                    "amount_idr",
                    None,
                    Some(idr_value(offer.plan.amount.get())?),
                )),
            );
            Ok(((attempt_id, superseded), events))
        })
    })
    .await;
    match result {
        Ok((attempt_id, superseded)) => {
            tracing::info!(
                b2b_invoice_id = %invoice_id,
                b2b_payment_attempt_id = %attempt_id,
                method_switched = superseded.is_some(),
                "corporate_payment_attempt_created"
            );
            if let Some(old) = superseded {
                cancel_at_gateway(payments, &old).await;
            }
        }
        Err(AuditedTxError::Work(StartFail::KeyTaken)) => {}
        Err(AuditedTxError::Work(StartFail::Corporate(e))) => return Err(e),
        Err(AuditedTxError::Audit(_)) => return Err(CorporateError::Internal("audit")),
        Err(AuditedTxError::Database { sqlstate }) => {
            return Err(if lock_state(sqlstate.as_deref()) {
                CorporateError::StatusConflict
            } else {
                CorporateError::Database
            });
        }
    }
    let row = repo::attempt_by_key(pool, key)
        .await
        .map_err(db)?
        .ok_or_else(|| corrupt("attempt_missing"))?;
    replay(
        pool,
        clock,
        payments,
        correlation_id,
        &actor,
        &context,
        client_id,
        invoice_id,
        &input,
        row,
    )
    .await
}

/// Membatalkan instruksi lama di penyedia bila didukung (best-effort, sesudah transaksi; pola `cancel_at_gateway` pasien).
/// Gagal atau tidak didukung tidak mengubah hasil: percobaan lama sudah `cancelled`; dana yang tetap masuk untuknya
/// melunasi invoice yang belum dibayar atau dicatat untuk Keuangan ([`super::gateway_payment_sink`]).
async fn cancel_at_gateway(payments: &CorporatePayments, reference: &str) {
    let Ok(r) = GatewayOrderRef::parse(reference) else {
        return;
    };
    match payments.gateway().cancel_payment(&r).await {
        Ok(()) | Err(GatewayError::Unsupported) => {}
        Err(e) => tracing::warn!(error = e.as_str(), "corporate_payment_cancel_failed"),
    }
}

fn lock_state(sqlstate: Option<&str>) -> bool {
    super::payment_repo::lock_conflict_code(sqlstate)
}

/// Kiriman ulang dengan kunci yang sama: isi wajib sama (`3006`), lalu instruksi aktif diambil ulang dari DOKU.
#[allow(clippy::too_many_arguments)] // konteks permintaan HR lengkap
async fn replay(
    pool: &PgPool,
    clock: &dyn Clock,
    payments: &CorporatePayments,
    correlation_id: CorrelationId,
    actor: &Actor,
    context: &AuditContext,
    client_id: Uuid,
    invoice_id: Uuid,
    input: &StartInput,
    row: AttemptRow,
) -> Result<StartedPayment, CorporateError> {
    if row.corporate_client_id != client_id
        || row.b2b_invoice_id != invoice_id
        || row.method_code != input.method_code
        || row.payment_method_fee_id != input.payment_method_fee_id
        || row.fee_idr != input.fee_idr
    {
        return Err(CorporateError::IdempotencyConflict);
    }
    issue_instruction(pool, clock, payments, correlation_id, actor, context, row).await
}

/// Mengambil ulang tautan instruksi aktif invoice perusahaan pemanggil (kunci tersimpan, replay `Request-Id`).
pub(super) async fn resume(
    pool: &PgPool,
    clock: &dyn Clock,
    payments: Option<&CorporatePayments>,
    scope: &CorporateScope,
    raw: &str,
) -> Result<StartedPayment, CorporateError> {
    let (invoice_id, client_id) = read::resolve(pool, scope, raw, RESUME_ROUTE).await?;
    let row = repo::latest_attempt(pool, client_id, invoice_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::StatusConflict)?;
    // Invoice yang sudah lunas (tangkapan atau data lama transfer manual), dibatalkan, atau sedang dialokasikan manual
    // tidak menerbitkan ulang tautan pembayaran (`3153`).
    let inv = repo::payable_invoice(pool, client_id, invoice_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)?;
    if inv.captured
        || inv.manual_allocation
        || InvoiceStatus::parse(&inv.status) != Some(InvoiceStatus::Issued)
    {
        return Err(CorporateError::InvoiceNotPayable);
    }
    let payments = payments.ok_or(CorporateError::PaymentNotReady)?;
    let actor = hr_actor(scope)?;
    let context = hr_context(scope, RESUME_ROUTE)?;
    issue_instruction(
        pool,
        clock,
        payments,
        scope.principal().correlation_id(),
        &actor,
        &context,
        row,
    )
    .await
}

fn create_request(row: &AttemptRow) -> Result<CreatePayment, CorporateError> {
    let bad = |_| corrupt("attempt_row_invalid");
    Ok(CreatePayment {
        attempt_id: row.id,
        idempotency_key: row.idempotency_key,
        payment_ref: GatewayOrderRef::parse(&row.gateway_order_ref)
            .map_err(|_| corrupt("attempt_ref_invalid"))?,
        amount: Idr::new(row.amount_idr),
        method: PaymentMethodCode::parse(&row.method_code).map_err(bad)?,
        due_minutes: DueMinutes::new(u32::try_from(row.due_minutes).unwrap_or(0)).map_err(bad)?,
        settlement: vec![
            SettlementInstruction::fix(&row.settlement_ref, Idr::new(row.clinic_share_idr))
                .map_err(bad)?,
        ],
    })
}

/// Hasil transisi sistem sesudah DOKU menjawab.
pub(super) enum AfterCall {
    Moved,
    Unchanged,
}

/// Memanggil DOKU untuk percobaan aktif `row` (tanpa transaksi terbuka), lalu mencatat jawabannya.
async fn issue_instruction(
    pool: &PgPool,
    clock: &dyn Clock,
    payments: &CorporatePayments,
    correlation_id: CorrelationId,
    actor: &Actor,
    context: &AuditContext,
    row: AttemptRow,
) -> Result<StartedPayment, CorporateError> {
    let now = clock.now();
    let status = parse_status(&row.status)?;
    match effective(status, row.expires_at, now) {
        AttemptStatus::Created | AttemptStatus::InstructionIssued => {}
        AttemptStatus::Captured => return Err(CorporateError::InvoiceNotPayable),
        AttemptStatus::Expired | AttemptStatus::Failed | AttemptStatus::Cancelled => {
            return Err(CorporateError::StatusConflict);
        }
    }
    let request = create_request(&row)?;
    let created = payments.gateway().create_payment(&request).await;
    let (to, reason, outcome) = match created {
        Ok(c) => (AttemptStatus::InstructionIssued, None, Ok(c)),
        Err(e) => {
            tracing::warn!(
                b2b_payment_attempt_id = %row.id,
                error = e.as_str(),
                "corporate_payment_create_failed"
            );
            match e {
                GatewayError::Timeout => return Err(CorporateError::UpstreamTimeout),
                GatewayError::Unavailable | GatewayError::InvalidResponse => {
                    return Err(CorporateError::UpstreamBadGateway);
                }
                GatewayError::Rejected => (
                    AttemptStatus::Failed,
                    Some("gateway_rejected"),
                    Err(CorporateError::UpstreamBadGateway),
                ),
                GatewayError::InvalidRequest(_) | GatewayError::Unsupported => (
                    AttemptStatus::Failed,
                    Some("gateway_request_invalid"),
                    Err(CorporateError::Internal("gateway_request_invalid")),
                ),
            }
        }
    };
    if !(status == AttemptStatus::InstructionIssued && to == AttemptStatus::InstructionIssued) {
        let session = outcome
            .as_ref()
            .ok()
            .map(|c: &CreatedPayment| (c.gateway_session_ref.clone(), c.expires_at));
        record_answer(
            pool,
            clock,
            correlation_id,
            actor.clone(),
            context.clone(),
            &row,
            to,
            reason,
            session,
        )
        .await?;
    }
    let created = outcome?;
    let PaymentInstruction::RedirectUrl(url) = created.instruction;
    let mut attempt = view(&row, locked_name(pool, &row).await?, now)?;
    attempt.status = AttemptStatus::InstructionIssued;
    Ok(StartedPayment {
        attempt,
        redirect_url: url,
    })
}

#[allow(clippy::too_many_arguments)] // satu jawaban DOKU lengkap
pub(super) async fn record_answer(
    pool: &PgPool,
    clock: &dyn Clock,
    correlation_id: CorrelationId,
    actor: Actor,
    context: AuditContext,
    row: &AttemptRow,
    to: AttemptStatus,
    reason: Option<&'static str>,
    session: Option<(String, Option<OffsetDateTime>)>,
) -> Result<AfterCall, CorporateError> {
    let (attempt_id, invoice_id, client_id) = (row.id, row.b2b_invoice_id, row.corporate_client_id);
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            if let Some((session_ref, gw_expires)) = &session {
                repo::insert_gateway_ref(&mut *conn, attempt_id, session_ref, *gw_expires)
                    .await
                    .map_err(|e| Err(db(e)))?;
            }
            let mut store = AttemptStatusStore {
                conn: &mut *conn,
                attempt_id,
                invoice_id,
                client_id,
                actor: AttemptActor::System,
                reason_code: reason,
                correlation_id,
            };
            let step = match status_flow::transition(&mut store, &AttemptRules, to).await {
                Ok(s) => s,
                // Jawaban ulang atau dana sudah masuk lebih dulu: status tidak dimundurkan.
                Err(status_flow::TransitionError::NotAllowed { .. }) => {
                    return Err(Ok::<AfterCall, CorporateError>(AfterCall::Unchanged));
                }
                Err(e) => return Err(Err(status_error(e))),
            };
            let event = attempt_event(
                actor,
                &context,
                client_id,
                attempt_id,
                step.version,
                step.from,
                to,
                reason,
            )
            .map_err(Err)?;
            Ok((AfterCall::Moved, vec![event]))
        })
    })
    .await;
    match result {
        Ok(a) => Ok(a),
        Err(AuditedTxError::Work(Ok(a))) => Ok(a),
        Err(AuditedTxError::Work(Err(e))) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(CorporateError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(CorporateError::Database),
    }
}

/// Menanyakan status percobaan `row` ke penyedia (cek status, ADR-015 butir 4) lalu menutup percobaan yang statusnya
/// final bukan dibayar (US-1922 AC6: gagal → `failed` alasan `gateway_failed`; kedaluwarsa → `expired` alasan
/// `gateway_expired`), supaya HR dapat memilih metode lagi. Dibayar tidak pernah ditetapkan di sini: hanya lewat
/// pemroses notifikasi dan penerima kanal korporat (US-1922 AC1). Status lain = tanpa perubahan. DOKU tidak terjangkau =
/// `4001`/`4002`, percobaan tetap terbuka.
pub(super) async fn settle_from_status(
    pool: &PgPool,
    clock: &dyn Clock,
    payments: &CorporatePayments,
    correlation_id: CorrelationId,
    context: AuditContext,
    row: &AttemptRow,
) -> Result<AfterCall, CorporateError> {
    let reference =
        GatewayOrderRef::parse(&row.gateway_order_ref).map_err(|_| corrupt("gateway_order_ref"))?;
    let report = match payments.gateway().payment_status(&reference).await {
        Ok(r) => r,
        Err(GatewayError::Timeout) => return Err(CorporateError::UpstreamTimeout),
        Err(e) => {
            tracing::warn!(
                b2b_payment_attempt_id = %row.id,
                error = e.as_str(),
                "corporate_payment_status_check_failed"
            );
            return Err(CorporateError::UpstreamBadGateway);
        }
    };
    let (to, reason) = match report.status {
        GatewayPaymentStatus::Failed | GatewayPaymentStatus::Cancelled => {
            (AttemptStatus::Failed, "gateway_failed")
        }
        GatewayPaymentStatus::Expired => (AttemptStatus::Expired, "gateway_expired"),
        _ => return Ok(AfterCall::Unchanged),
    };
    record_answer(
        pool,
        clock,
        correlation_id,
        Actor::system(),
        context,
        row,
        to,
        Some(reason),
        None,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{date, datetime};

    fn invoice(status: &str, order: &str) -> PayableInvoice {
        PayableInvoice {
            id: new_id(),
            corporate_order_id: new_id(),
            total_idr: 1_221_000,
            due_date: date!(2027 - 03 - 10),
            status: status.into(),
            version: 1,
            order_status: order.into(),
            partner_id: new_id(),
            partner_subtotal_idr: 1_000_000,
            partner_tax_idr: 110_000,
            company_deleted: false,
            replaced: false,
            captured: false,
            manual_allocation: false,
        }
    }

    // trace: US-1921 AC4 (invoice Lunas, Dibatalkan, lewat jatuh tempo, atau pesanan Dibatalkan tidak dapat dibayar)
    #[test]
    fn only_an_open_invoice_before_its_due_end_is_payable() {
        let now = datetime!(2027-03-10 10:00 UTC);
        let ok = invoice("issued", "awaiting_payment");
        assert_eq!(payable_minutes(&ok, now, 60).ok(), Some(60));
        for (s, o) in [
            ("paid", "paid_awaiting_schedule"),
            ("cancelled", "awaiting_payment"),
            ("issued", "cancelled"),
        ] {
            assert!(matches!(
                payable_minutes(&invoice(s, o), now, 60),
                Err(CorporateError::InvoiceNotPayable)
            ));
        }
        for f in [
            |i: &mut PayableInvoice| i.replaced = true,
            |i: &mut PayableInvoice| i.company_deleted = true,
            |i: &mut PayableInvoice| i.captured = true,
            |i: &mut PayableInvoice| i.manual_allocation = true,
        ] {
            let mut i = invoice("issued", "awaiting_payment");
            f(&mut i);
            assert!(payable_minutes(&i, now, 60).is_err());
        }
        assert!(payable_minutes(&ok, datetime!(2027-03-10 17:00 UTC), 60).is_err());
    }

    #[test]
    fn open_attempts_past_expiry_read_as_expired() {
        let now = datetime!(2027-03-10 10:00 UTC);
        let past = datetime!(2027-03-10 09:59 UTC);
        assert_eq!(
            effective(AttemptStatus::InstructionIssued, past, now),
            AttemptStatus::Expired
        );
        assert_eq!(
            effective(AttemptStatus::Created, now, now),
            AttemptStatus::Expired
        );
        assert_eq!(
            effective(AttemptStatus::Captured, past, now),
            AttemptStatus::Captured
        );
        assert_eq!(
            effective(
                AttemptStatus::InstructionIssued,
                datetime!(2027-03-10 10:01 UTC),
                now
            ),
            AttemptStatus::InstructionIssued
        );
    }

    // trace: ADR-009 butir 7 (daftar izin audit percobaan tanpa ID settlement dan URL)
    #[test]
    fn attempt_policy_is_valid_and_excludes_gateway_secrets() {
        assert!(ATTEMPT_POLICY.validate().is_ok());
        let names: Vec<&str> = ATTEMPT_POLICY.fields().iter().map(|f| f.name()).collect();
        for banned in [
            "bank_account_settlement_id",
            "gateway_order_ref",
            "gateway_session_ref",
            "redirect_url",
            "gateway_transaction_ref",
        ] {
            assert!(!names.contains(&banned), "{banned}");
        }
    }
}
