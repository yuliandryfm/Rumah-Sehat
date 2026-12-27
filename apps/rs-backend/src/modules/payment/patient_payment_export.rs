//! Pembayaran dan refund pesanan pasien untuk salinan data pribadi (US-1604 AC1, TD-1420; T1 EP-16, ADR-015).
//! Dipanggil modul `privacy` lewat `payment::api` hanya dengan ID pesanan milik pasien pemohon yang sudah disaring
//! modul `ordering`; tanpa pemeriksaan kepemilikan di sini. Hanya membaca, tanpa audit.
//!
//! Isi minimal (KEPUTUSAN-3441): pembayaran yang diterima (waktu dana diterima, nominal = "Total" bukti pembayaran,
//! kode metode, dan nama tampilan metode yang dilihat pasien saat memilih, TD-2362) dan setiap refund pesanan (status
//! dari sudut pandang pasien, nominal, waktu). Tidak ikut: referensi dan kunci idempotensi payment gateway, ID
//! transaksi penyedia, isi notifikasi penyedia, rincian harga rekanan, margin, dan MDR (AB-13), serta
//! data rekening tujuan refund.
//!
//! Percobaan pembayaran yang tidak dibayar (TD-2361) = percobaan tanpa penerimaan dana (`payment_receipt`) sama sekali:
//! waktu dibuat, kode dan nama metode, nominal, batas bayar (`expires_at`), dan status terakhir (`pending`, `failed`,
//! `expired`, `cancelled`). Percobaan yang dananya diterima tetapi tidak mengonfirmasi pesanan bukan "tidak dibayar".
//!
//! Dana diterima yang tidak mengonfirmasi pesanan (TD-2561) = `payment_receipt` dengan hasil `duplicate` (pembayaran
//! ganda), `amount_mismatch` (nominal tidak sesuai), atau `late_unavailable` (terlambat, slot/stok tidak tersedia):
//! waktu dana diterima, nominal yang diterima, kode hasil, kode dan nama metode, dan refund atas dana itu bila ada
//! (status sudut pandang pasien, nominal, waktu; refund yang sama juga tercantum di daftar refund pesanan). Pola isi
//! minimal KEPUTUSAN-3441: tanpa referensi transaksi penyedia, notifikasi, atau kunci idempotensi.
//!
//! Nama metode = `display_name` tarif yang dikunci pada harga terkunci percobaan yang dibayar (sama dengan "Metode" di
//! bukti pembayaran, KEPUTUSAN-1806): ID tarif dibaca dari `order_price_lock` lewat `ordering::api` (tanpa SQL lintas
//! modul), nama dari tarif milik modul ini.

use super::domain::{AttemptStatus, ReceiptOutcome};
use super::error::PaymentError;
use super::patient_payment_export_repo as repo;
use super::refund::{PatientRefundStatus, PatientRefundSummary};
use super::refund_domain::RefundStatus;
use super::refund_repo;
use crate::modules::ordering::api as ordering;
use foundation::Uuid;
use sqlx::PgPool;
use std::collections::HashMap;
use time::OffsetDateTime;

/// Pembayaran yang diterima untuk satu pesanan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedPayment {
    /// Waktu dana diterima menurut penyedia.
    pub paid_at: OffsetDateTime,
    /// Nominal yang dibayar (= "Total" bukti pembayaran).
    pub amount_idr: i64,
    /// Kode metode pembayaran percobaan yang dibayar.
    pub method_code: String,
    /// Nama tampilan metode: tarif yang dikunci pada harga terkunci percobaan yang dibayar (TD-2362).
    pub method_name: String,
}

/// Satu percobaan pembayaran tanpa dana masuk (TD-2361).
#[derive(Debug, Clone)]
pub struct UnpaidAttempt {
    /// Instruksi pembayaran dibuat.
    pub created_at: OffsetDateTime,
    /// Kode metode yang dipilih pasien.
    pub method_code: String,
    /// Nama tampilan metode: tarif yang dikunci pada harga terkunci percobaan ini.
    pub method_name: String,
    /// Nominal yang harus dibayar.
    pub amount_idr: i64,
    /// Batas bayar instruksi.
    pub expires_at: OffsetDateTime,
    /// Status terakhir percobaan.
    pub status: &'static str,
    /// Status terakhir berubah.
    pub status_updated_at: OffsetDateTime,
}

/// Dana diterima yang tidak mengonfirmasi pesanan (TD-2561).
#[derive(Debug, Clone)]
pub struct UnconfirmedReceipt {
    /// Waktu dana diterima menurut penyedia.
    pub received_at: OffsetDateTime,
    /// Nominal yang diterima.
    pub amount_idr: i64,
    /// Kode hasil penerimaan: `duplicate` | `amount_mismatch` | `late_unavailable`.
    pub outcome: &'static str,
    /// Kode metode percobaan yang menerima dana.
    pub method_code: String,
    /// Nama tampilan metode: tarif yang dikunci pada harga terkunci percobaan itu.
    pub method_name: String,
    /// Refund atas dana ini; `None` bila belum ada.
    pub refund: Option<PatientRefundSummary>,
}

/// Pembayaran dan refund satu pesanan di salinan.
#[derive(Debug, Clone, Default)]
pub struct OrderPaymentRecord {
    /// Pembayaran yang diterima; `None` bila pesanan tidak pernah dibayar.
    pub captured: Option<CapturedPayment>,
    /// Refund pesanan, terbaru dulu.
    pub refunds: Vec<PatientRefundSummary>,
    /// Percobaan pembayaran tanpa dana masuk, terbaru dulu (TD-2361).
    pub unpaid_attempts: Vec<UnpaidAttempt>,
    /// Dana diterima yang tidak mengonfirmasi pesanan, terbaru dulu (TD-2561).
    pub unconfirmed_receipts: Vec<UnconfirmedReceipt>,
}

/// Pembayaran, refund, percobaan tak dibayar, dan dana yang tidak mengonfirmasi pesanan `order_ids`. Pesanan tanpa
/// semuanya tidak ada di hasil. Kode status refund, status percobaan, atau hasil penerimaan yang tidak dikenal, refund
/// tanpa status, atau nama metode yang tidak ditemukan = [`PaymentError::Database`] (data tidak konsisten; tidak disalin
/// sebagian).
pub(super) async fn order_payments(
    pool: &PgPool,
    order_ids: &[Uuid],
) -> Result<HashMap<Uuid, OrderPaymentRecord>, PaymentError> {
    let mut out: HashMap<Uuid, OrderPaymentRecord> = HashMap::new();
    if order_ids.is_empty() {
        return Ok(out);
    }
    let captures = repo::captures_of_orders(pool, order_ids).await?;
    let unpaid = repo::unpaid_attempts_of_orders(pool, order_ids).await?;
    let unconfirmed = repo::unconfirmed_receipts_of_orders(pool, order_ids).await?;
    let lock_ids = captures
        .iter()
        .map(|c| c.order_price_lock_id)
        .chain(unpaid.iter().map(|a| a.order_price_lock_id))
        .chain(unconfirmed.iter().map(|r| r.order_price_lock_id))
        .collect();
    let names = method_names(pool, lock_ids).await?;
    for c in captures {
        // Lapis DB menjamin harga terkunci dan tarifnya ada (FK): tidak ada = data tidak konsisten, tidak disalin
        // sebagian.
        let Some(method_name) = names.get(&c.order_price_lock_id) else {
            tracing::error!("patient_data_export_payment_method_missing");
            return Err(PaymentError::Database);
        };
        out.entry(c.patient_order_id).or_default().captured = Some(CapturedPayment {
            paid_at: c.received_at,
            amount_idr: c.amount_idr,
            method_code: c.payment_method_code,
            method_name: method_name.clone(),
        });
    }
    for a in unpaid {
        let Some(method_name) = names.get(&a.order_price_lock_id) else {
            tracing::error!("patient_data_export_payment_method_missing");
            return Err(PaymentError::Database);
        };
        let Some(status) = AttemptStatus::parse(&a.status) else {
            tracing::error!("patient_data_export_attempt_status_unknown");
            return Err(PaymentError::Database);
        };
        out.entry(a.patient_order_id)
            .or_default()
            .unpaid_attempts
            .push(UnpaidAttempt {
                created_at: a.created_at,
                method_code: a.payment_method_code,
                method_name: method_name.clone(),
                amount_idr: a.amount_idr,
                expires_at: a.expires_at,
                status: status.as_str(),
                status_updated_at: a.status_updated_at,
            });
    }
    for r in unconfirmed {
        let Some(method_name) = names.get(&r.order_price_lock_id) else {
            tracing::error!("patient_data_export_payment_method_missing");
            return Err(PaymentError::Database);
        };
        let outcome = match ReceiptOutcome::parse(&r.outcome) {
            Some(o) if o != ReceiptOutcome::Captured => o,
            _ => {
                tracing::error!("patient_data_export_receipt_outcome_unknown");
                return Err(PaymentError::Database);
            }
        };
        let refund = match (
            r.refund_id,
            r.refund_amount_idr,
            r.refund_created_at,
            r.refund_status.as_deref().map(RefundStatus::parse),
            r.refund_updated_at,
        ) {
            (None, ..) => None,
            (Some(_), Some(amount_idr), Some(created_at), Some(Some(status)), Some(updated_at)) => {
                Some(PatientRefundSummary {
                    status: PatientRefundStatus::of(status),
                    amount_idr,
                    created_at,
                    updated_at,
                })
            }
            // Refund tanpa proyeksi status atau dengan kode tidak dikenal: data tidak konsisten.
            _ => {
                tracing::error!("patient_data_export_refund_status_unknown");
                return Err(PaymentError::Database);
            }
        };
        out.entry(r.patient_order_id)
            .or_default()
            .unconfirmed_receipts
            .push(UnconfirmedReceipt {
                received_at: r.received_at,
                amount_idr: r.amount_received_idr,
                outcome: outcome.as_str(),
                method_code: r.payment_method_code,
                method_name: method_name.clone(),
                refund,
            });
    }
    for r in refund_repo::refunds_of_orders(pool, order_ids).await? {
        let Some(status) = RefundStatus::parse(&r.status) else {
            tracing::error!("patient_data_export_refund_status_unknown");
            return Err(PaymentError::Database);
        };
        out.entry(r.patient_order_id)
            .or_default()
            .refunds
            .push(PatientRefundSummary {
                status: PatientRefundStatus::of(status),
                amount_idr: r.amount_idr,
                created_at: r.created_at,
                updated_at: r.updated_at,
            });
    }
    Ok(out)
}

/// Nama tampilan metode per harga terkunci `lock_ids` (tangkapan, percobaan tak dibayar, dan dana yang tidak
/// mengonfirmasi pesanan): ID tarif dari
/// `order_price_lock` lewat `ordering::api`, nama dari tarif milik modul ini. Harga terkunci atau tarif yang tidak
/// ditemukan tidak ada di hasil.
async fn method_names(
    pool: &PgPool,
    mut lock_ids: Vec<Uuid>,
) -> Result<HashMap<Uuid, String>, PaymentError> {
    lock_ids.sort_unstable();
    lock_ids.dedup();
    if lock_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let fees = ordering::price_lock_fees(pool, &lock_ids)
        .await
        .map_err(|_| PaymentError::Database)?;
    let mut fee_ids: Vec<Uuid> = fees.iter().map(|(_, fee)| *fee).collect();
    fee_ids.sort_unstable();
    fee_ids.dedup();
    let names: HashMap<Uuid, String> = repo::method_display_names(pool, &fee_ids)
        .await?
        .into_iter()
        .collect();
    Ok(fees
        .into_iter()
        .filter_map(|(lock, fee)| names.get(&fee).map(|n| (lock, n.clone())))
        .collect())
}
