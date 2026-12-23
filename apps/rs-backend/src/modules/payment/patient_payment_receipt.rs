//! Bukti pembayaran pesanan pendaftaran klinik/lab untuk pasien (US-804 AC1, AC2 sebagian; BR-040, BR-014). Bukan aksi
//! sensitif (PRD US-804 "Audit: tidak ada aksi sensitif"): hanya membaca, tanpa event audit.
//!
//! Bukti ada bila pesanan punya tangkapan dana (`payment_capture`, satu per pesanan): pesanan yang kemudian dibatalkan
//! atau selesai tetap punya bukti. Isinya: nomor transaksi (= nomor pesanan `RS-YYMMDD-XXXXXX`, wireframe A07 layar 5),
//! waktu dana diterima server, rincian harga dari harga terkunci percobaan yang dibayar (harga layanan satu angka, PPN,
//! ongkos kirim, biaya transaksi, total; AB-13 tanpa harga rekanan, margin, dan MDR), metode, dan nama rekanan pemberi
//! layanan. PPN Rp0: hanya layanan "Bebas PPN" yang dapat dibayar (KEPUTUSAN-1802/1803), sama dengan ringkasan
//! pembayaran (US-804 AC2 "baris pajak sebagaimana rincian harga"). Pernyataan bahwa Ruang Sehat berperan sebagai
//! platform adalah teks tetap di aplikasi; isi wajib pajak dan identitas *merchant of record* `[TIDAK DIKETAHUI]`
//! (sisa PT-28, L-12).
//!
//! Bukti yang sama dikirim ke email (TD-750 butir a, KEPUTUSAN-1806): [`PatientReceiptSource`] memberi pekerja email
//! modul `notification` bukti pesanan milik akun penerima, dibaca saat kirim.

use super::error::PatientPaymentError as E;
use super::patient_payment_repo as repo;
use crate::modules::notification::api::{
    PaymentReceiptFacts, PaymentReceiptSource, ReceiptFuture, ReceiptLookupError,
};
use crate::modules::ordering::api::{self as ordering, OrderingError, PayableKind};
use authz::Principal;
use foundation::Uuid;
use sqlx::PgPool;
use time::OffsetDateTime;

/// Bukti pembayaran satu pesanan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PaymentReceiptView {
    pub(super) order_id: Uuid,
    /// Nomor transaksi (nomor pesanan).
    pub(super) transaction_number: String,
    /// Waktu dana diterima (cek status penyedia membenarkan dana).
    pub(super) paid_at: OffsetDateTime,
    pub(super) partner_name: String,
    pub(super) method_code: String,
    pub(super) method_name: String,
    pub(super) service_price_idr: i64,
    pub(super) tax_idr: i64,
    pub(super) shipping_fee_idr: i64,
    pub(super) transaction_fee_idr: i64,
    pub(super) total_paid_idr: i64,
}

fn ordering_err(e: OrderingError) -> E {
    match e {
        OrderingError::NotFound => E::NotFound,
        OrderingError::Database => E::Database,
        _ => E::Internal("ordering"),
    }
}

/// Bukti pembayaran pesanan `order_id` milik pemanggil. Pesanan pasien lain atau tidak ada = `404` `3001` (KU-03);
/// pesanan tanpa tangkapan dana = `409` `3214`. Tidak menulis apa pun.
pub(super) async fn receipt(
    pool: &PgPool,
    principal: &Principal,
    order_id: Uuid,
    kind: PayableKind,
) -> Result<PaymentReceiptView, E> {
    // Rute per jenis: pesanan jenis lain di rute ini = `3001` (ADR-038 butir 12).
    ordering::payable_order(pool, principal.account_id(), order_id, kind)
        .await
        .map_err(ordering_err)?;
    receipt_of_account(pool, principal.account_id(), order_id).await
}

/// Bukti pembayaran pesanan `order_id` milik pasien akun `account_id` (aturan sama dengan [`receipt`]).
async fn receipt_of_account(
    pool: &PgPool,
    account_id: Uuid,
    order_id: Uuid,
) -> Result<PaymentReceiptView, E> {
    let reg = ordering::payable_order_any(pool, account_id, order_id)
        .await
        .map_err(ordering_err)?;
    let capture = {
        let mut conn = pool.acquire().await.map_err(|_| E::Database)?;
        repo::capture_of_order(&mut conn, order_id)
            .await
            .map_err(|_| E::Database)?
    }
    .ok_or(E::ReceiptUnavailable)?;
    let pricing =
        ordering::receipt_pricing(pool, order_id, reg.partner_id, capture.order_price_lock_id)
            .await
            .map_err(ordering_err)?;
    // Lapis DB menjamin tangkapan = nominal percobaan = total terkunci (FK komposit, `ck_payment_capture_matches`).
    if pricing.total_idr != capture.amount_idr {
        tracing::error!(patient_order_id = %order_id, "patient_payment_receipt_amount_mismatch");
        return Err(E::Internal("receipt_amount_mismatch"));
    }
    let method_name = {
        let mut conn = pool.acquire().await.map_err(|_| E::Database)?;
        repo::method_display_name(&mut conn, pricing.payment_method_fee_id)
            .await
            .map_err(|_| E::Database)?
    }
    .ok_or(E::Internal("payment_method_fee_missing"))?;
    Ok(PaymentReceiptView {
        order_id,
        transaction_number: reg.order_number,
        paid_at: capture.received_at,
        partner_name: pricing.partner_name,
        method_code: pricing.method_code,
        method_name,
        service_price_idr: pricing.service_price_idr,
        tax_idr: 0,
        shipping_fee_idr: pricing.shipping_fee_idr,
        transaction_fee_idr: pricing.transaction_fee_idr,
        total_paid_idr: pricing.total_idr,
    })
}

/// Total yang dibayar pasien per pesanan untuk riwayat pendaftaran (US-406 AC1 "total pembayaran"): nominal tangkapan
/// dana, yang di lapis DB sama dengan nominal percobaan dan total harga terkunci (`ck_payment_capture_matches`), sama
/// dengan "Total" di bukti pembayaran. Pesanan tanpa tangkapan (belum dibayar, kedaluwarsa sebelum dibayar) tidak ada
/// di hasil. Tanpa pemeriksaan kepemilikan: pemanggil (modul `ordering`) hanya mengirim ID pesanan milik pasien
/// pemanggil yang sudah disaring. Tidak menulis apa pun dan bukan aksi sensitif.
pub(super) async fn paid_totals(
    pool: &PgPool,
    order_ids: &[Uuid],
) -> Result<std::collections::HashMap<Uuid, i64>, super::error::PaymentError> {
    if order_ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let rows = repo::captured_amounts(pool, order_ids).await?;
    Ok(rows
        .into_iter()
        .map(|r| (r.patient_order_id, r.amount_idr))
        .collect())
}

/// Sumber bukti untuk email "Pembayaran berhasil dan bukti bayar" (US-804 AC1): isi sama persis dengan bukti di
/// aplikasi, dibaca saat kirim dengan aturan kepemilikan yang sama (pesanan milik pasien akun penerima). Tanpa audit
/// (bukan aksi sensitif) dan tanpa nilai bukti di log.
pub struct PatientReceiptSource {
    pool: PgPool,
}

impl PatientReceiptSource {
    /// Sumber atas pool database aplikasi.
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

impl PaymentReceiptSource for PatientReceiptSource {
    fn receipt(&self, account_id: Uuid, order_id: Uuid) -> ReceiptFuture<'_> {
        Box::pin(async move {
            match receipt_of_account(&self.pool, account_id, order_id).await {
                Ok(v) => Ok(Some(PaymentReceiptFacts {
                    transaction_number: v.transaction_number,
                    paid_at: v.paid_at,
                    provider_name: v.partner_name,
                    method_name: v.method_name,
                    service_price_idr: v.service_price_idr,
                    tax_idr: v.tax_idr,
                    shipping_fee_idr: v.shipping_fee_idr,
                    transaction_fee_idr: v.transaction_fee_idr,
                    total_paid_idr: v.total_paid_idr,
                })),
                Err(E::NotFound | E::ReceiptUnavailable) => Ok(None),
                Err(E::Database) => Err(ReceiptLookupError),
                // Data bukti tidak konsisten: tidak dikirim (job gagal final `receipt_unavailable`), dicatat tanpa nilai.
                Err(_) => {
                    tracing::error!(
                        patient_order_id = %order_id,
                        "patient_payment_receipt_email_unavailable"
                    );
                    Ok(None)
                }
            }
        })
    }
}
