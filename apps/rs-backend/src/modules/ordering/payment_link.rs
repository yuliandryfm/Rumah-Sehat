//! Sisi pemesanan dari pembayaran pesanan pendaftaran klinik/lab (US-802 slice 2, US-402 AC2, US-801 AC1/AC5). Modul
//! kritis T1 (harga dan pembayaran, ADR-015). Dipanggil modul `payment` lewat `api`; modul ini tidak memanggil penyedia
//! pembayaran.
//!
//! - [`payable_registration`]: pesanan milik pemanggil (milik pasien lain atau tidak ada = `3001`, KU-03) beserta harga
//!   layanan saat ini (AB-17: harga rekanan yang dibenarkan rekanan saat pemesanan + margin **berlaku sekarang**, sehingga
//!   perubahan margin sebelum pembayaran dibuat tampil sebagai total baru, US-801 AC5). Layanan yang perlakuan PPN-nya
//!   bukan "Bebas PPN" tidak dapat dibayar (gagal-tertutup): kolom pajak pesanan pasien belum diputuskan (KEPUTUSAN-669,
//!   TD-123) sehingga PPN tidak dapat dikunci (AB-10a, AB-17); layanan belum ditandai tidak dapat dipesan
//!   (KEPUTUSAN-1140).
//! - [`lock_registration_in_tx`], [`insert_price_lock_in_tx`]: dipakai transaksi pembuatan percobaan pembayaran.
//! - [`confirm_paid_in_tx`]: pesanan "Terkonfirmasi" oleh sistem setelah tangkapan dana (US-402 AC2, US-802 AC2), event
//!   E-09, dan pesan "pesanan terbayar" ke rekanan di outbox integrasi di transaksi yang sama (ADR-014 butir 2).
//!   Rekanan tanpa integrasi aktif = tanpa baris outbox, peringatan log, dan tindak lanjut manual tim RS.
//! - [`expire_unpaid_in_tx`]: pesanan "Kedaluwarsa" oleh sistem saat nominal dana berbeda (US-802 AC3) dan
//!   penahanan slotnya dilepas.
//! - [`elapsed_hold_orders`], [`expire_elapsed_hold_in_tx`]: job kedaluwarsa PB-07 (US-402 AC1, US-802 AC4): pesanan
//!   "Menunggu pembayaran" yang penahanan slotnya habis menjadi "Kedaluwarsa" oleh sistem dan penahanannya dilepas.
//! - [`receipt_pricing`]: rincian harga terkunci dan nama rekanan untuk bukti pembayaran (US-804 AC1).

use super::domain::{OrderStatus, RegistrationKind};
use super::error::OrderingError;
use super::payment_repo::{self as prepo, NewPriceLock};
use super::repo::{OrderStatusStore, RepoError};
use super::service::{
    PATIENT_ORDER_POLICY, catalog_err, parameter_duration, profile_err, repo_err,
};
use crate::modules::catalog::api::{self as catalog, MarginSource, MarginTerms, TaxTreatment};
use crate::modules::identity::api as identity;
use crate::modules::integration_gateway::api::{
    OutboundError, OutboundMessage, OutboundMessageType, enqueue_partner_message,
};
use crate::modules::payment::api as payment;
use crate::modules::platform::api::{self as platform, ParameterKey};
use crate::modules::profile::api as profile;
use audit::{
    Actor, AuditContext, AuditEvent, Code, EventCode, FieldChange, ObjectRef, Outcome, Subject,
    Value,
};
use foundation::{CorrelationId, Uuid, new_id};
use sqlx::{PgConnection, PgPool};
use status_flow::{TransitionError, TransitionRules};
use time::OffsetDateTime;

/// Jenis entitas rujukan baris outbox pesanan pasien.
pub const PATIENT_ORDER_ENTITY: &str = "patient_order";

/// Sumber harga satu pesanan (satu sumber per harga terkunci, `ck_order_price_lock_single_source`, ADR-038 butir 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceSource {
    /// Harga rekanan salinan pemesanan pendaftaran klinik/lab (`order_price_quote.partner_service_price_id`).
    PartnerServicePrice {
        /// `partner_service_price.id`.
        id: Uuid,
        /// Jenis pesanan (`clinic_registration` | `lab_registration`): lingkup PB-01 yang disalin bersama harga
        /// terkunci (DD A8.8, TD-1608).
        order_kind: &'static str,
    },
    /// Tarif konsultasi tenaga kesehatan yang berlaku saat pembayaran dibuat (`consultation_rate.id`).
    ConsultationRate(Uuid),
}

/// Harga layanan satu pesanan saat ini (internal; harga rekanan dan margin tidak pernah ke respons pasien, AB-13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServicePrice {
    /// Sumber harga.
    pub source: PriceSource,
    /// Sumber margin berlaku sekarang.
    pub margin_source: MarginSource,
    /// Nilai margin berlaku sekarang.
    pub margin: MarginTerms,
    /// Harga rekanan (satu orang, satu unit).
    pub partner_total_idr: i64,
    /// Margin setelah pembulatan per unit (AB-11a).
    pub margin_total_idr: i64,
    /// Harga layanan = harga rekanan + margin (satu angka ke pasien, US-801 AC1).
    pub price_total_idr: i64,
}

/// Ketersediaan harga untuk dibayar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistrationPrice {
    /// Harga layanan dapat dikunci.
    Ready(ServicePrice),
    /// Layanan berstatus PPN `taxable` atau belum ditandai: tidak dapat dibayar (gagal-tertutup, lihat modul).
    TaxNotSupported,
    /// Pilihan layanan tidak tampil lagi atau margin/harga tidak tersedia.
    Unavailable,
}

/// Pesanan pendaftaran yang akan dibayar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayableRegistration {
    /// `patient_order.id`.
    pub order_id: Uuid,
    /// Pasien pemilik pesanan (pemanggil): untuk gerbang persetujuan pembayaran (`privacy::api`, TD-739).
    pub patient_id: Uuid,
    /// Nomor pesanan.
    pub order_number: String,
    /// Jenis pesanan (`clinic_registration` | `lab_registration`), juga lingkup PB-01.
    pub order_kind: &'static str,
    /// Rekanan pelaksana.
    pub partner_id: Uuid,
    /// Mulai jadwal (dasar batas pembatalan PB-01, US-801 AC3).
    pub scheduled_start_at: OffsetDateTime,
    /// Status "Menunggu pembayaran".
    pub awaiting_payment: bool,
    /// Kode status pesanan.
    pub status: &'static str,
    /// Batas penahanan slot PB-07.
    pub hold_expires_at: Option<OffsetDateTime>,
    /// Harga layanan saat ini.
    pub price: RegistrationPrice,
}

fn price_of(
    partner_service_price_id: Uuid,
    kind: RegistrationKind,
    unit: &catalog::OfferUnitPrice,
) -> RegistrationPrice {
    RegistrationPrice::Ready(ServicePrice {
        source: PriceSource::PartnerServicePrice {
            id: partner_service_price_id,
            order_kind: kind.as_str(),
        },
        margin_source: unit.margin_source,
        margin: unit.margin,
        partner_total_idr: unit.unit_partner_price_idr,
        margin_total_idr: unit.unit_margin_idr,
        price_total_idr: unit.unit_price_idr,
    })
}

/// Pesanan pendaftaran `order_id` milik akun pasien `account_id` beserta harga layanan saat ini. Tidak ada atau milik
/// pasien lain = [`OrderingError::NotFound`] (KU-03). Tidak menulis apa pun.
pub async fn payable_registration(
    pool: &PgPool,
    account_id: Uuid,
    order_id: Uuid,
) -> Result<PayableRegistration, OrderingError> {
    let patient_id = profile::patient_id_of_account(pool, account_id)
        .await
        .map_err(profile_err)?
        .ok_or(OrderingError::NotFound)?;
    let row = prepo::payable_row(pool, patient_id, order_id)
        .await
        .map_err(repo_err)?
        .ok_or(OrderingError::NotFound)?;
    let status = OrderStatus::parse(&row.status).ok_or(OrderingError::Internal("order_status"))?;
    let kind =
        RegistrationKind::parse(&row.order_kind).ok_or(OrderingError::Internal("order_kind"))?;
    let price = match catalog::offer_tax_treatment(pool, row.offer_id)
        .await
        .map_err(catalog_err)?
    {
        Some(TaxTreatment::Exempt) => {
            let offer = catalog::registration_offer(pool, row.offer_id)
                .await
                .map_err(catalog_err)?;
            match offer.and_then(|o| o.price) {
                Some(base) => {
                    match catalog::quote_with_partner_price(&base, row.unit_partner_price_idr) {
                        Some(unit) => price_of(row.partner_service_price_id, kind, &unit),
                        None => RegistrationPrice::Unavailable,
                    }
                }
                None => RegistrationPrice::Unavailable,
            }
        }
        Some(TaxTreatment::Taxable) | None => RegistrationPrice::TaxNotSupported,
    };
    // Salinan harga pemesanan selalu sah terhadap CHECK; nilai ini hanya untuk log ketika margin berubah.
    if let RegistrationPrice::Ready(p) = price
        && p.price_total_idr != row.unit_price_idr
    {
        tracing::info!(patient_order_id = %row.order_id, "registration_price_changed_before_payment");
    }
    Ok(PayableRegistration {
        order_id: row.order_id,
        patient_id,
        order_number: row.order_number,
        order_kind: kind.as_str(),
        partner_id: row.partner_id,
        scheduled_start_at: row.scheduled_start_at,
        awaiting_payment: status == OrderStatus::AwaitingPayment,
        status: status.as_str(),
        hold_expires_at: row.hold_expires_at,
        price,
    })
}

/// Jenis pesanan yang dibayar lewat satu rute pembayaran pasien (ADR-038 butir 4: rute konsultasi dicerminkan dari rute
/// klinik/lab). Pesanan jenis lain di rute itu = tidak ada (`3001`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayableKind {
    /// Pendaftaran klinik/lab (`/patient/v1/clinic-lab-registrations/...`).
    Registration,
    /// Sesi konsultasi (`/patient/v1/consultation-bookings/...`).
    Consultation,
}

impl PayableKind {
    /// Batas akhir instruksi bayar dari batas penahanan `hold`: pesanan konsultasi berakhir `G` = 1 menit lebih awal
    /// supaya notifikasi yang sedikit terlambat masih jatuh di dalam penahanan (ADR-038 butir 3.1); klinik/lab = `hold`.
    pub fn payment_deadline(self, hold: Option<OffsetDateTime>) -> Option<OffsetDateTime> {
        match self {
            Self::Registration => hold,
            Self::Consultation => {
                hold.map(|h| h - super::consultation_domain::CONSULTATION_PAYMENT_NOTIFY_SLACK)
            }
        }
    }

    /// Jenis dari kode `patient_order.order_kind`.
    pub fn of_order_kind(order_kind: &str) -> Self {
        if order_kind == super::consultation_domain::CONSULTATION_KIND {
            Self::Consultation
        } else {
            Self::Registration
        }
    }
}

/// Pesanan `order_id` milik akun pasien `account_id` jenis apa pun yang dapat dibayar pasien (halaman bayar simulasi dan
/// bukti pembayaran lewat notifikasi, yang hanya tahu ID pesanan). Tidak ada di kedua jenis = `3001`.
pub async fn payable_order_any(
    pool: &PgPool,
    account_id: Uuid,
    order_id: Uuid,
) -> Result<PayableRegistration, OrderingError> {
    match payable_registration(pool, account_id, order_id).await {
        Err(OrderingError::NotFound) => {
            super::consultation_payment::payable_consultation(pool, account_id, order_id).await
        }
        other => other,
    }
}

/// Pesanan `order_id` jenis `kind` milik akun pasien `account_id` beserta harga saat ini (lihat
/// [`payable_registration`] dan `payable_consultation`). Tidak menulis.
pub async fn payable_order(
    pool: &PgPool,
    account_id: Uuid,
    order_id: Uuid,
    kind: PayableKind,
) -> Result<PayableRegistration, OrderingError> {
    match kind {
        PayableKind::Registration => payable_registration(pool, account_id, order_id).await,
        PayableKind::Consultation => {
            super::consultation_payment::payable_consultation(pool, account_id, order_id).await
        }
    }
}

/// Mengunci proyeksi status pesanan `order_id` jenis `kind` di transaksi pembuatan percobaan pembayaran. Pesanan
/// konsultasi juga diperiksa ulang (tenaga kesehatan dan PPN profesi, ADR-038 butir 3.6 dan 4). `None` = bukan pesanan
/// jenis itu.
pub async fn lock_payable_in_tx(
    conn: &mut PgConnection,
    order_id: Uuid,
    kind: PayableKind,
) -> Result<Option<LockedRegistration>, OrderingError> {
    match kind {
        PayableKind::Registration => lock_registration_in_tx(conn, order_id).await,
        PayableKind::Consultation => {
            super::consultation_payment::lock_consultation_payment_in_tx(conn, order_id).await
        }
    }
}

/// Ringkasan aturan pembatalan pesanan terjadwal di ringkasan pembayaran (US-801 AC3; RF-01, RF-02, PB-01).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CancellationTerms {
    /// PB-01 lingkup jenis pesanan dalam jam (satuan PB-01 selalu jam, DD A6.3): yang berlaku sekarang sebelum
    /// pembayaran, nilai terkunci sesudahnya.
    pub refund_window_hours: i64,
    /// Batas pembatalan berbayar-kembali = mulai jadwal − PB-01. Pembatalan sesudahnya tanpa refund (RF-02).
    pub refund_cutoff_at: OffsetDateTime,
    /// Batas itu sudah lewat menurut jam server.
    pub refund_cutoff_passed: bool,
}

/// US-801 AC3: aturan pembatalan untuk ringkasan pembayaran pesanan `reg`. Tidak menulis.
///
/// - Pesanan "Menunggu pembayaran": PB-01 yang berlaku `now` untuk lingkup jenis pesanan (nilai yang akan dikunci bila
///   pasien membayar sekarang).
/// - Pesanan yang sudah dibayar (ada tangkapan dana): PB-01 yang mengikat pesanan, yaitu salinan di harga terkunci
///   percobaan yang dibayar (`order_parameter_snapshot`, AB-17, US-812 AC2, TD-1608; paruh pertama TD-1041), sama dengan
///   nilai yang dipakai pembatalan sesudah bayar (`cancel_paid`). Nilai sekarang tidak pernah dipakai.
/// - Pesanan lain yang tidak pernah dibayar (misalnya kedaluwarsa atau dibatalkan sebelum bayar) = `None`.
///
/// PB-01 belum berlaku, salinannya tidak ada, atau nilainya rusak = `None` dengan log galat, bukan galat seluruh
/// ringkasan (tanpa angka bawaan; TD-1041, KEPUTUSAN-2321).
pub async fn cancellation_terms(
    pool: &PgPool,
    reg: &PayableRegistration,
    now: OffsetDateTime,
) -> Result<Option<CancellationTerms>, OrderingError> {
    let mut conn = pool.acquire().await.map_err(|_| OrderingError::Database)?;
    if !reg.awaiting_payment {
        let Some(funds) = payment::captured_funds_in_tx(&mut conn, reg.order_id)
            .await
            .map_err(|_| OrderingError::Database)?
        else {
            return Ok(None);
        };
        let window =
            super::cancel_paid::locked_pb_01(&mut conn, funds.order_price_lock_id, reg.order_kind)
                .await?;
        return Ok(window.and_then(|w| terms_from_window(w, reg.scheduled_start_at, now)));
    }
    let key =
        ParameterKey::new("pb_01", reg.order_kind).ok_or(OrderingError::Internal("pb_01_key"))?;
    let Some(value) = platform::business_parameter_at(&mut conn, key, now)
        .await
        .map_err(|_| OrderingError::Database)?
    else {
        tracing::error!("pb_01_missing");
        return Ok(None);
    };
    let terms = terms_from(value.value, value.unit, reg.scheduled_start_at, now);
    if terms.is_none() {
        // TD-1041: nilai PB-01 rusak tidak menggagalkan seluruh pilihan pembayaran; aturan pembatalan tidak tampil
        // (tanpa angka bawaan). Tidak ada nominal atau harga yang dihitung dari nilai ini.
        tracing::error!(unit = value.unit.as_str(), "pb_01_invalid");
    }
    Ok(terms)
}

/// Batas pembatalan dari PB-01 `value` `unit`. `None` bila nilainya tidak sah (nol, negatif, satuan bukan durasi, atau
/// di luar rentang waktu).
fn terms_from(
    value: i64,
    unit: platform::ParameterUnit,
    scheduled_start_at: OffsetDateTime,
    now: OffsetDateTime,
) -> Option<CancellationTerms> {
    terms_from_window(parameter_duration(value, unit)?, scheduled_start_at, now)
}

/// Batas pembatalan dari jendela PB-01 `window`. `None` bila batasnya di luar rentang waktu.
fn terms_from_window(
    window: time::Duration,
    scheduled_start_at: OffsetDateTime,
    now: OffsetDateTime,
) -> Option<CancellationTerms> {
    let cutoff = scheduled_start_at.checked_sub(window)?;
    Some(CancellationTerms {
        refund_window_hours: window.whole_hours(),
        refund_cutoff_at: cutoff,
        refund_cutoff_passed: now > cutoff,
    })
}

/// Proyeksi status pesanan yang dikunci di transaksi pembayaran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedRegistration {
    /// Status "Menunggu pembayaran".
    pub awaiting_payment: bool,
    /// Status "Kedaluwarsa".
    pub expired: bool,
    /// Batas penahanan slot PB-07.
    pub hold_expires_at: Option<OffsetDateTime>,
    /// Rekanan pelaksana (tenant event refund RF-12/RF-13/RF-14, US-806).
    pub partner_id: Uuid,
}

/// Mengunci proyeksi status pesanan `order_id` (`FOR UPDATE`). `None` = bukan pesanan pendaftaran.
pub async fn lock_registration_in_tx(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<LockedRegistration>, OrderingError> {
    let Some(r) = prepo::lock_for_payment(conn, order_id)
        .await
        .map_err(repo_err)?
    else {
        return Ok(None);
    };
    let status = OrderStatus::parse(&r.status).ok_or(OrderingError::Internal("order_status"))?;
    Ok(Some(LockedRegistration {
        awaiting_payment: status == OrderStatus::AwaitingPayment,
        expired: status == OrderStatus::Expired,
        hold_expires_at: r.hold_expires_at,
        partner_id: r.partner_id,
    }))
}

/// Biaya metode yang dikunci bersama harga layanan (AB-12, AB-17).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedFee<'a> {
    /// `payment_method_fee.id` segmen pasien.
    pub payment_method_fee_id: Uuid,
    /// Kode metode.
    pub method_code: &'a str,
    /// Biaya transaksi bagi pasien (Rp0 untuk QRIS).
    pub transaction_fee_idr: i64,
    /// MDR QRIS terkonfigurasi (hanya QRIS).
    pub expected_mdr_idr: Option<i64>,
    /// Total yang dibayar pasien.
    pub total_idr: i64,
}

/// Menulis harga terkunci (DD A8.6) untuk pesanan `order_id`; mengembalikan ID-nya. Pemanggil sudah mengunci pesanan
/// dengan [`lock_payable_in_tx`]. Bersama harga, nilai parameter yang berlaku `now` disalin ke
/// `order_parameter_snapshot` (DD A8.8, AB-17): pendaftaran klinik/lab PB-01 lingkup jenis pesanannya (TD-1608), tarif
/// konsultasi PB-01 (lingkup `consultation`), PB-02, dan PB-03 (ADR-038 butir 4). Parameter tidak ada =
/// [`OrderingError::Unavailable`] (gagal-tertutup, tanpa angka bawaan).
pub async fn insert_price_lock_in_tx(
    conn: &mut PgConnection,
    account_id: Uuid,
    order_id: Uuid,
    price: &ServicePrice,
    fee: &LockedFee<'_>,
    now: OffsetDateTime,
) -> Result<Uuid, OrderingError> {
    let (margin_rule_id, default_margin_id) = match price.margin_source {
        MarginSource::Rule(id) => (Some(id), None),
        MarginSource::Default(id) => (None, Some(id)),
    };
    let (margin_type, margin_percent_bp, margin_fixed_idr) = match price.margin {
        MarginTerms::PercentBp(bp) => ("percent", Some(bp), None),
        MarginTerms::FixedIdr(v) => ("fixed", None, Some(v)),
    };
    let share = price
        .partner_total_idr
        .checked_sub(fee.expected_mdr_idr.unwrap_or(0))
        .filter(|v| *v >= 0)
        .ok_or(OrderingError::Internal("partner_share"))?;
    let (partner_service_price_id, consultation_rate_id) = match price.source {
        PriceSource::PartnerServicePrice { id, .. } => (Some(id), None),
        PriceSource::ConsultationRate(id) => (None, Some(id)),
    };
    let id = new_id();
    prepo::insert_price_lock(
        &mut *conn,
        &NewPriceLock {
            id,
            created_by: account_id,
            order_id,
            partner_service_price_id,
            consultation_rate_id,
            margin_rule_id,
            default_margin_id,
            margin_type,
            margin_percent_bp,
            margin_fixed_idr,
            service_partner_total_idr: price.partner_total_idr,
            service_margin_total_idr: price.margin_total_idr,
            service_price_total_idr: price.price_total_idr,
            payment_method_fee_id: fee.payment_method_fee_id,
            payment_method_code: fee.method_code,
            transaction_fee_idr: fee.transaction_fee_idr,
            expected_mdr_idr: fee.expected_mdr_idr,
            expected_partner_share_idr: share,
            total_idr: fee.total_idr,
        },
    )
    .await
    .map_err(repo_err)?;
    match price.source {
        PriceSource::PartnerServicePrice { order_kind, .. } => {
            super::consultation_payment::insert_parameter_snapshot_in_tx(
                conn,
                account_id,
                id,
                &[("pb_01", order_kind)],
                now,
            )
            .await?;
        }
        PriceSource::ConsultationRate(_) => {
            super::consultation_payment::insert_parameter_snapshot_in_tx(
                conn,
                account_id,
                id,
                &super::consultation_payment::SNAPSHOT_PARAMETERS,
                now,
            )
            .await?;
        }
    }
    Ok(id)
}

/// Bagian rekanan pada harga terkunci sebuah pesanan (dasar refund kelompok penyebab platform, US-807 AC3, AB-34).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockedPartnerShare {
    /// Harga rekanan terkunci.
    pub service_partner_total_idr: i64,
    /// MDR QRIS yang dipotong dari bagian rekanan (`None` untuk metode non-QRIS).
    pub expected_mdr_idr: Option<i64>,
    /// Bagian rekanan = harga rekanan dikurangi MDR.
    pub expected_partner_share_idr: i64,
    /// Total dibayar pasien.
    pub total_idr: i64,
}

/// Bagian rekanan harga terkunci `lock_id` milik pesanan `order_id`, di transaksi pemanggil (`None` bila harga terkunci
/// itu bukan milik pesanan tersebut). Dipakai modul `payment` saat klaim disetujui. Tidak menulis.
pub async fn locked_partner_share_in_tx(
    conn: &mut PgConnection,
    order_id: Uuid,
    lock_id: Uuid,
) -> Result<Option<LockedPartnerShare>, OrderingError> {
    Ok(prepo::lock_partner_share(conn, order_id, lock_id)
        .await
        .map_err(repo_err)?
        .map(|r| LockedPartnerShare {
            service_partner_total_idr: r.service_partner_total_idr,
            expected_mdr_idr: r.expected_mdr_idr,
            expected_partner_share_idr: r.expected_partner_share_idr,
            total_idr: r.total_idr,
        }))
}

/// Tarif metode yang dikunci pada harga terkunci `lock_id` (`None` bila tidak ada).
pub async fn price_lock_fee(pool: &PgPool, lock_id: Uuid) -> Result<Option<Uuid>, OrderingError> {
    prepo::price_lock_fee(pool, lock_id).await.map_err(repo_err)
}

/// Tarif metode yang dikunci pada harga terkunci `lock_ids`, sebagai pasangan `(lock_id, payment_method_fee_id)`; ID
/// yang tidak ada tidak dikembalikan. Untuk nama metode di salinan data pribadi (US-1604, TD-2362) tanpa SQL lintas
/// modul. Tidak menulis.
pub async fn price_lock_fees(
    pool: &PgPool,
    lock_ids: &[Uuid],
) -> Result<Vec<(Uuid, Uuid)>, OrderingError> {
    if lock_ids.is_empty() {
        return Ok(Vec::new());
    }
    prepo::price_lock_fees(pool, lock_ids)
        .await
        .map_err(repo_err)
}

/// Sistem mengonfirmasi pesanan yang dibayar: dari "Menunggu pembayaran", atau dari "Kedaluwarsa" bila dana terlambat
/// masih dapat dilayani (US-802 AC5).
pub(super) struct SystemConfirms;

impl TransitionRules<OrderStatus> for SystemConfirms {
    fn allows(&self, from: Option<OrderStatus>, to: OrderStatus) -> bool {
        matches!(
            (from, to),
            (
                Some(OrderStatus::AwaitingPayment | OrderStatus::Expired),
                OrderStatus::Confirmed
            )
        )
    }
}

/// Sistem menjadikan pesanan yang belum dibayar "Kedaluwarsa" (US-802 AC3).
pub(super) struct SystemExpires;

impl TransitionRules<OrderStatus> for SystemExpires {
    fn allows(&self, from: Option<OrderStatus>, to: OrderStatus) -> bool {
        matches!(
            (from, to),
            (Some(OrderStatus::AwaitingPayment), OrderStatus::Expired)
        )
    }
}

/// Galat transisi sistem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemTransitionError {
    /// Status terkini tidak mengizinkan transisi (tanpa efek).
    NotAllowed,
    /// Sementara (database, persaingan): transaksi pemanggil dibatalkan dan dicoba lagi.
    Unavailable,
    /// Data tidak sesuai harapan.
    Corrupt,
}

pub(super) fn transition_error(
    e: TransitionError<OrderStatus, RepoError>,
) -> SystemTransitionError {
    match e {
        TransitionError::NotAllowed { .. } => SystemTransitionError::NotAllowed,
        TransitionError::Contended | TransitionError::Store(RepoError::Unavailable) => {
            SystemTransitionError::Unavailable
        }
        _ => SystemTransitionError::Corrupt,
    }
}

#[allow(clippy::too_many_arguments)] // satu titik pembuatan event; semua argumen wajib
pub(super) fn status_event<S: super::repo::OrderStatusCode>(
    action: &'static str,
    context: &AuditContext,
    order_id: Uuid,
    care_recipient_id: Option<Uuid>,
    partner_id: Uuid,
    version: i32,
    from: Option<S>,
    to: S,
) -> Result<AuditEvent, SystemTransitionError> {
    let value = |s: &str| Value::code(s).map_err(|_| SystemTransitionError::Corrupt);
    let mut e = AuditEvent::new(
        EventCode::E09,
        Code::new(action).map_err(|_| SystemTransitionError::Corrupt)?,
        Actor::system(),
        ObjectRef::with_uuid(&PATIENT_ORDER_POLICY, order_id).version(version),
    )
    .tenant(partner_id)
    .outcome(Outcome::success())
    .context(context)
    .change(FieldChange::new(
        "status",
        from.map(|f| value(f.code())).transpose()?,
        Some(value(to.code())?),
    ));
    if let Some(cr) = care_recipient_id {
        e = e.subject(Subject::care_recipient(cr));
    }
    Ok(e)
}

#[allow(clippy::too_many_arguments)] // satu transisi sistem; semua argumen wajib
pub(super) async fn system_transition<R: TransitionRules<OrderStatus> + Sync>(
    conn: &mut PgConnection,
    order_id: Uuid,
    rules: &R,
    to: OrderStatus,
    reason_code: Option<&'static str>,
    correlation_id: CorrelationId,
    action: &'static str,
    context: &AuditContext,
    now: OffsetDateTime,
) -> Result<(AuditEvent, prepo::LockedRow), SystemTransitionError> {
    let locked = prepo::lock_for_payment(&mut *conn, order_id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?
        .ok_or(SystemTransitionError::Corrupt)?;
    let kind = super::domain::RegistrationKind::parse(&locked.order_kind)
        .ok_or(SystemTransitionError::Corrupt)?;
    let mut store = OrderStatusStore {
        conn: &mut *conn,
        order_id,
        order_kind: kind.as_str(),
        event_id: new_id(),
        actor_account_id: None,
        actor_partner_id: None,
        reason_code,
        correlation_id,
        at: now,
    };
    let step = status_flow::transition(&mut store, rules, to)
        .await
        .map_err(transition_error)?;
    let event = status_event(
        action,
        context,
        order_id,
        locked.care_recipient_id,
        locked.partner_id,
        step.version,
        step.from,
        to,
    )?;
    Ok((event, locked))
}

/// Hasil konfirmasi pesanan terbayar.
#[derive(Debug)]
pub struct PaidConfirmation {
    /// Event E-09 perubahan status pesanan.
    pub event: AuditEvent,
    /// Pesan "pesanan terbayar" tertulis di outbox integrasi; `false` = rekanan tanpa integrasi aktif (tindak lanjut
    /// manual tim RS).
    pub partner_notified: bool,
    /// Akun pasien pemilik pesanan untuk notifikasi "Pembayaran berhasil dan bukti bayar" (US-804 AC1); `None` bila
    /// pemiliknya tidak lagi punya akun (dihapus/dianonimkan).
    pub patient_account_id: Option<Uuid>,
    /// Tenaga kesehatan sesi konsultasi yang wajib diberi tahu di transaksi yang sama (US-304 AC2, ADR-038 butir 11);
    /// `None` untuk pendaftaran klinik/lab (tanpa tenaga kesehatan Ruang Sehat).
    pub practitioner: Option<PractitionerNotice>,
}

/// Penerima pemberitahuan sesi konsultasi baru di sisi tenaga kesehatan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PractitionerNotice {
    /// Akun realm `nakes` tenaga kesehatan sesi.
    pub account_id: Uuid,
    /// Dikonfirmasi pada atau sesudah jam mulai sesi: templat "sesi sudah dimulai, pasien menunggu"
    /// (`[USER]` KEPUTUSAN-2026, ADR-038 butir 11).
    pub session_started: bool,
}

/// Mengonfirmasi pesanan `order_id` yang sudah punya tangkapan dana (lapis DB `ck_order_state_confirmed_requires_capture`)
/// dan menulis pesan "pesanan terbayar" ke rekanan di transaksi `conn` yang sama (US-402 AC2). Batas percobaan pesan =
/// jadwal mulai (ADR-014 butir 4).
pub async fn confirm_paid_in_tx(
    conn: &mut PgConnection,
    order_id: Uuid,
    correlation_id: CorrelationId,
    context: &AuditContext,
    now: OffsetDateTime,
) -> Result<PaidConfirmation, SystemTransitionError> {
    // TD-1584: akun pemilik dikunci bersama sebelum pesanan menjadi Terkonfirmasi (lihat `consultation_payment`).
    let owner = prepo::lock_for_payment(&mut *conn, order_id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?
        .ok_or(SystemTransitionError::Corrupt)?;
    let owner_account = profile::account_id_of_patient(&mut *conn, owner.patient_id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?;
    if let Some(account_id) = owner_account {
        identity::lock_patient_account_shared(&mut *conn, account_id)
            .await
            .map_err(|_| SystemTransitionError::Unavailable)?;
    }
    let (event, locked) = system_transition(
        &mut *conn,
        order_id,
        &SystemConfirms,
        OrderStatus::Confirmed,
        Some("payment_captured"),
        correlation_id,
        "patient_order_paid",
        context,
        now,
    )
    .await?;
    let msg = OutboundMessage {
        event_id: new_id(),
        partner_id: locked.partner_id,
        message_type: OutboundMessageType::OrderPaid,
        entity_type: PATIENT_ORDER_ENTITY,
        entity_id: order_id,
        hold: None,
        deadline_at: Some(locked.scheduled_start_at),
        correlation_id,
    };
    let partner_notified = match enqueue_partner_message(conn, &msg, now).await {
        Ok(()) => true,
        Err(OutboundError::NotConfigured) => {
            tracing::warn!(
                patient_order_id = %order_id,
                "patient_order_paid_partner_not_integrated"
            );
            false
        }
        Err(OutboundError::Internal) => return Err(SystemTransitionError::Unavailable),
        Err(_) => return Err(SystemTransitionError::Corrupt),
    };
    let patient_account_id = profile::account_id_of_patient(&mut *conn, locked.patient_id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?;
    Ok(PaidConfirmation {
        event,
        partner_notified,
        patient_account_id,
        practitioner: None,
    })
}

/// Menjadikan pesanan `order_id` "Kedaluwarsa" oleh sistem dengan alasan `reason_code` (US-802 AC3: nominal dana
/// berbeda) dan melepas penahanan slotnya (DD A8.9) di transaksi `conn` yang sama, seperti
/// [`expire_elapsed_hold_in_tx`]: setiap jalan "Menunggu pembayaran" → "Kedaluwarsa" tidak meninggalkan penahanan
/// (KEPUTUSAN-2320). Pesanan yang tidak lagi "Menunggu pembayaran" = [`SystemTransitionError::NotAllowed`] tanpa efek.
/// Penahanan yang sudah tidak ada dicatat di log galat tanpa membatalkan transaksi: transaksi pemanggil mencatat dana
/// yang masuk (antrean Keuangan RF-14), yang tidak boleh hilang karena data penahanan. `now` = jam aplikasi pemanggil,
/// waktu event status (TD-2520).
pub async fn expire_unpaid_in_tx(
    conn: &mut PgConnection,
    order_id: Uuid,
    reason_code: &'static str,
    correlation_id: CorrelationId,
    context: &AuditContext,
    now: OffsetDateTime,
) -> Result<AuditEvent, SystemTransitionError> {
    let (event, _) = system_transition(
        &mut *conn,
        order_id,
        &SystemExpires,
        OrderStatus::Expired,
        Some(reason_code),
        correlation_id,
        "patient_order_expired",
        context,
        now,
    )
    .await?;
    let released = prepo::delete_hold(&mut *conn, order_id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?;
    if released != 1 {
        tracing::error!(
            patient_order_id = %order_id,
            released,
            "patient_order_expired_hold_missing"
        );
    }
    Ok(event)
}

/// Pesanan pendaftaran "Menunggu pembayaran" yang penahanan slotnya (PB-07) sudah habis pada `now`, paling banyak
/// `limit`, yang paling lama habis lebih dulu. Tidak menulis apa pun; pesanan diputuskan ulang oleh
/// [`expire_elapsed_hold_in_tx`].
pub async fn elapsed_hold_orders(
    pool: &PgPool,
    now: OffsetDateTime,
    limit: i64,
) -> Result<Vec<Uuid>, OrderingError> {
    prepo::elapsed_hold_orders(pool, now, limit.max(1))
        .await
        .map_err(repo_err)
}

/// Pesanan yang dijadikan "Kedaluwarsa" karena batas bayar PB-07 habis.
#[derive(Debug)]
pub struct ElapsedHoldExpiry {
    /// Event E-09 perubahan status pesanan.
    pub event: AuditEvent,
    /// Rekanan pelaksana (tenant event percobaan pembayaran).
    pub partner_id: Uuid,
}

/// Menjadikan pesanan `order_id` "Kedaluwarsa" oleh sistem karena penahanan slot PB-07 habis pada `now` (US-402 AC1,
/// US-802 AC4; transisi PRD §3.6 "PB-07 habis", alasan `pb_07_elapsed`) dan melepas penahanan slotnya (DD A8.9), di
/// transaksi `conn` milik pemanggil. Diperiksa ulang di bawah kunci (`FOR UPDATE SKIP LOCKED`): pesanan yang sudah
/// berubah status, penahanannya belum habis, atau sedang dipegang transaksi lain = `Ok(None)` tanpa efek, sehingga job
/// aman dijalankan berulang dan di beberapa instans worker. Dana yang datang sesudahnya dicatat penerima notifikasi
/// sebagai `late_unavailable` (pesanan tidak lagi menunggu pembayaran dan tanpa penahanan).
pub async fn expire_elapsed_hold_in_tx(
    conn: &mut PgConnection,
    order_id: Uuid,
    now: OffsetDateTime,
    correlation_id: CorrelationId,
    context: &AuditContext,
) -> Result<Option<ElapsedHoldExpiry>, SystemTransitionError> {
    let Some(kind) = prepo::lock_elapsed_hold(&mut *conn, order_id, now)
        .await
        .map_err(|e| match e {
            RepoError::Corrupt => SystemTransitionError::Corrupt,
            _ => SystemTransitionError::Unavailable,
        })?
    else {
        return Ok(None);
    };
    // Pesanan konsultasi (ADR-038 butir 3.5): fungsi yang sama dengan pengambilalihan penahanan.
    if kind == super::consultation_domain::CONSULTATION_KIND {
        return super::consultation_payment::expire_unpaid_consultation_in_tx(
            conn,
            order_id,
            "pb_07_elapsed",
            correlation_id,
            context,
            now,
        )
        .await
        .map(|(event, partner_id)| Some(ElapsedHoldExpiry { event, partner_id }));
    }
    let (event, locked) = system_transition(
        &mut *conn,
        order_id,
        &SystemExpires,
        OrderStatus::Expired,
        Some("pb_07_elapsed"),
        correlation_id,
        "patient_order_expired",
        context,
        now,
    )
    .await?;
    let released = prepo::delete_hold(&mut *conn, order_id)
        .await
        .map_err(|_| SystemTransitionError::Unavailable)?;
    if released != 1 {
        return Err(SystemTransitionError::Corrupt);
    }
    Ok(Some(ElapsedHoldExpiry {
        event,
        partner_id: locked.partner_id,
    }))
}

/// Rincian bukti pembayaran dari sisi pemesanan (US-804 AC1): nama rekanan pemberi layanan dan harga terkunci
/// percobaan yang dibayar. Harga rekanan, margin, dan MDR tidak ikut (AB-13).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptPricing {
    /// Nama tampilan rekanan pelaksana.
    pub partner_name: String,
    /// Tarif metode yang dikunci.
    pub payment_method_fee_id: Uuid,
    /// Kode metode yang dikunci.
    pub method_code: String,
    /// Harga layanan (satu angka).
    pub service_price_idr: i64,
    /// Ongkos kirim (Rp0 untuk pendaftaran).
    pub shipping_fee_idr: i64,
    /// Biaya transaksi metode (Rp0 untuk QRIS).
    pub transaction_fee_idr: i64,
    /// Total yang dibayar.
    pub total_idr: i64,
}

/// Rincian harga terkunci `lock_id` milik pesanan `order_id` dan nama rekanan `partner_id`. Harga terkunci pesanan lain
/// atau tidak ada = [`OrderingError::Internal`] (data tidak konsisten). Tidak menulis apa pun.
pub async fn receipt_pricing(
    pool: &PgPool,
    order_id: Uuid,
    partner_id: Uuid,
    lock_id: Uuid,
) -> Result<ReceiptPricing, OrderingError> {
    let lock = prepo::lock_breakdown(pool, lock_id)
        .await
        .map_err(repo_err)?
        .filter(|l| l.patient_order_id == order_id)
        .ok_or(OrderingError::Internal("price_lock_missing"))?;
    let partner = catalog::partner_cards(pool, &[partner_id])
        .await
        .map_err(catalog_err)?
        .into_iter()
        .find(|p| p.id == partner_id)
        .ok_or(OrderingError::Internal("partner_missing"))?;
    Ok(ReceiptPricing {
        partner_name: partner.display_name,
        payment_method_fee_id: lock.payment_method_fee_id,
        method_code: lock.payment_method_code,
        service_price_idr: lock.service_price_total_idr,
        shipping_fee_idr: lock.shipping_fee_idr,
        transaction_fee_idr: lock.transaction_fee_idr,
        total_idr: lock.total_idr,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-802 AC2, AC3, AC5 (transisi sistem pesanan pendaftaran)
    #[test]
    fn system_rules_follow_the_transition_table() {
        use OrderStatus::*;
        assert!(SystemConfirms.allows(Some(AwaitingPayment), Confirmed));
        assert!(SystemConfirms.allows(Some(Expired), Confirmed));
        for from in [
            None,
            Some(Confirmed),
            Some(CancelledByPatient),
            Some(Completed),
        ] {
            assert!(!SystemConfirms.allows(from, Confirmed));
        }
        assert!(SystemExpires.allows(Some(AwaitingPayment), Expired));
        for from in [None, Some(Confirmed), Some(Expired)] {
            assert!(!SystemExpires.allows(from, Expired));
        }
    }

    // trace: US-801 AC3 (batas pembatalan RF-01/RF-02 = mulai jadwal − PB-01; tepat di batas masih berbayar-kembali)
    #[test]
    fn cancellation_cutoff_is_schedule_start_minus_pb_01() {
        use platform::ParameterUnit;
        use time::macros::datetime;
        let start = datetime!(2027-03-10 09:00 +07:00);
        let t = terms_from(
            24,
            ParameterUnit::Hour,
            start,
            datetime!(2027-03-09 08:00 +07:00),
        )
        .unwrap();
        assert_eq!(t.refund_window_hours, 24);
        assert_eq!(t.refund_cutoff_at, datetime!(2027-03-09 09:00 +07:00));
        assert!(!t.refund_cutoff_passed);
        let at = terms_from(
            24,
            ParameterUnit::Hour,
            start,
            datetime!(2027-03-09 09:00 +07:00),
        )
        .unwrap();
        assert!(!at.refund_cutoff_passed);
        let late = terms_from(
            24,
            ParameterUnit::Hour,
            start,
            datetime!(2027-03-09 09:00:01 +07:00),
        )
        .unwrap();
        assert!(late.refund_cutoff_passed);
        // Nilai tidak sah, satuan yang bukan durasi, atau di luar rentang waktu: tanpa aturan pembatalan (bukan angka
        // bawaan) dan tanpa galat yang menggagalkan pilihan pembayaran (TD-1041).
        for (v, u) in [
            (0, ParameterUnit::Hour),
            (-1, ParameterUnit::Hour),
            (24, ParameterUnit::Count),
            (24, ParameterUnit::Workday),
            (i64::MAX, ParameterUnit::Day),
            (100_000_000, ParameterUnit::Day),
        ] {
            assert_eq!(terms_from(v, u, start, start), None, "{v} {}", u.as_str());
        }
    }
}
