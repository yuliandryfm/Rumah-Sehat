//! Pembayaran dan refund pesanan pasien untuk salinan data pribadi (US-1604 AC1, TD-1420; T1 EP-16, ADR-015).
//! Dipanggil modul `privacy` lewat `payment::api` hanya dengan ID pesanan milik pasien pemohon yang sudah disaring
//! modul `ordering`; tanpa pemeriksaan kepemilikan di sini. Hanya membaca, tanpa audit.
//!
//! Isi minimal (KEPUTUSAN-3441): pembayaran yang diterima (waktu dana diterima, nominal = "Total" bukti pembayaran,
//! kode metode, dan nama tampilan metode yang dilihat pasien saat memilih, TD-2362) dan setiap refund pesanan (status
//! dari sudut pandang pasien, nominal, waktu). Tidak ikut: referensi dan kunci idempotensi payment gateway, ID
//! transaksi penyedia, isi notifikasi penyedia, rincian harga rekanan, margin, dan MDR (AB-13), serta
//! data rekening tujuan refund. Percobaan pembayaran yang tidak dibayar dinyatakan di `omitted_categories` salinan.
//!
//! Nama metode = `display_name` tarif yang dikunci pada harga terkunci percobaan yang dibayar (sama dengan "Metode" di
//! bukti pembayaran, KEPUTUSAN-1806): ID tarif dibaca dari `order_price_lock` lewat `ordering::api` (tanpa SQL lintas
//! modul), nama dari tarif milik modul ini.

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

/// Pembayaran dan refund satu pesanan di salinan.
#[derive(Debug, Clone, Default)]
pub struct OrderPaymentRecord {
    /// Pembayaran yang diterima; `None` bila pesanan tidak pernah dibayar.
    pub captured: Option<CapturedPayment>,
    /// Refund pesanan, terbaru dulu.
    pub refunds: Vec<PatientRefundSummary>,
}

/// Pembayaran dan refund pesanan `order_ids`. Pesanan tanpa pembayaran dan tanpa refund tidak ada di hasil. Kode
/// status refund yang tidak dikenal = [`PaymentError::Database`] (data tidak konsisten; tidak disalin sebagian).
pub(super) async fn order_payments(
    pool: &PgPool,
    order_ids: &[Uuid],
) -> Result<HashMap<Uuid, OrderPaymentRecord>, PaymentError> {
    let mut out: HashMap<Uuid, OrderPaymentRecord> = HashMap::new();
    if order_ids.is_empty() {
        return Ok(out);
    }
    let captures = repo::captures_of_orders(pool, order_ids).await?;
    let names = method_names(pool, &captures).await?;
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

/// Nama tampilan metode per harga terkunci tangkapan `captures`: ID tarif dari `order_price_lock` lewat
/// `ordering::api`, nama dari tarif milik modul ini. Harga terkunci atau tarif yang tidak ditemukan tidak ada di hasil.
async fn method_names(
    pool: &PgPool,
    captures: &[repo::ExportCaptureRow],
) -> Result<HashMap<Uuid, String>, PaymentError> {
    let mut lock_ids: Vec<Uuid> = captures.iter().map(|c| c.order_price_lock_id).collect();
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
