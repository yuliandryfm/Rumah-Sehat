//! Sisi pemesanan laporan transaksi pasien Keuangan (US-811 AC1; T1 ADR-015). Modul `payment` menggabungkan hasilnya
//! dengan tangkapan dana. Hanya membaca; tanpa data pasien, penerima layanan, atau jadwal.
//!
//! "Transaksi" = pesanan yang dikonfirmasi oleh pembayaran: transisi sistem ke "Terkonfirmasi" dengan alasan
//! `payment_captured` (`payment_link::confirm_paid_in_tx` dan padanan konsultasi). Pesanan yang kedaluwarsa atau
//! dibatalkan sebelum dibayar tidak termasuk; dana yang tidak menjadi pembayaran ada di antrean refund manual (TD-1205).

use super::error::OrderingError;
use super::finance_report_repo as repo;
use super::service::{catalog_err, repo_err};
use crate::modules::catalog::api as catalog;
use foundation::Uuid;
use sqlx::PgPool;
use time::OffsetDateTime;

/// Jenis pesanan yang sah (DD A8.1 `order_kind`).
pub const ORDER_KINDS: [&str; 5] = [
    "consultation",
    "clinic_registration",
    "lab_registration",
    "home_visit",
    "product",
];

/// Kode status pesanan yang dapat dicapai sesudah pembayaran (PRD §3.6; gabungan jenis pesanan yang sudah punya
/// transisi). "Menunggu pembayaran" dan "Kedaluwarsa" tidak ada: pesanan terbayar tidak kembali ke sana.
pub const PAID_ORDER_STATUSES: [&str; 9] = [
    "confirmed",
    "cancelled_by_patient",
    "cancelled_by_partner",
    "cancelled_by_system",
    "checked_in",
    "patient_no_show",
    "completed",
    "in_progress",
    "health_worker_no_show",
];

/// Filter laporan. Pemanggil sudah memvalidasi `order_kind` dan `status` terhadap [`ORDER_KINDS`] dan
/// [`PAID_ORDER_STATUSES`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaidOrderFilter {
    /// Awal periode (termasuk).
    pub from: Option<OffsetDateTime>,
    /// Akhir periode (tidak termasuk).
    pub to: Option<OffsetDateTime>,
    /// Rekanan pelaksana.
    pub partner_id: Option<Uuid>,
    /// Jenis pesanan.
    pub order_kind: Option<String>,
    /// Status pesanan kini.
    pub status: Option<String>,
}

/// Posisi halaman: `(waktu konfirmasi, ID event)` baris terakhir.
pub type PaidOrderPosition = (OffsetDateTime, Uuid);

/// Satu pesanan terbayar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaidOrder {
    /// ID event konfirmasi (bagian posisi halaman).
    pub event_id: Uuid,
    /// Waktu konfirmasi oleh pembayaran.
    pub paid_at: OffsetDateTime,
    /// `patient_order.id`.
    pub order_id: Uuid,
    /// Nomor pesanan (`RS-YYMMDD-XXXXXX`).
    pub order_number: String,
    /// Jenis pesanan.
    pub order_kind: String,
    /// Rekanan pelaksana.
    pub partner_id: Uuid,
    /// Nama tampilan rekanan (termasuk yang terhapus lunak atau tidak aktif).
    pub partner_name: String,
    /// Status pesanan kini.
    pub status: String,
}

/// Satu halaman pesanan terbayar, terbaru dulu, paling banyak `limit` baris. Tidak menulis.
pub async fn paid_orders_page(
    pool: &PgPool,
    filter: &PaidOrderFilter,
    after: Option<PaidOrderPosition>,
    limit: i64,
) -> Result<Vec<PaidOrder>, OrderingError> {
    let rows = repo::paid_orders_page(
        pool,
        &repo::PaidFilter {
            from: filter.from,
            to: filter.to,
            partner_id: filter.partner_id,
            order_kind: filter.order_kind.as_deref(),
            status: filter.status.as_deref(),
        },
        after,
        limit,
    )
    .await
    .map_err(repo_err)?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let mut partner_ids: Vec<Uuid> = rows.iter().map(|r| r.partner_id).collect();
    partner_ids.sort_unstable();
    partner_ids.dedup();
    let partners = catalog::partner_cards(pool, &partner_ids)
        .await
        .map_err(catalog_err)?;
    rows.into_iter()
        .map(|r| {
            let partner = partners
                .iter()
                .find(|p| p.id == r.partner_id)
                .ok_or(OrderingError::Internal("partner_missing"))?;
            Ok(PaidOrder {
                event_id: r.event_id,
                paid_at: r.paid_at,
                order_id: r.order_id,
                order_number: r.order_number,
                order_kind: r.order_kind,
                partner_id: r.partner_id,
                partner_name: partner.display_name.clone(),
                status: r.status,
            })
        })
        .collect()
}

/// Rincian harga terkunci satu percobaan pembayaran (Rupiah).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockAmounts {
    /// `order_price_lock.id`.
    pub lock_id: Uuid,
    /// Pesanan pemilik harga terkunci.
    pub order_id: Uuid,
    /// Harga rekanan (sebelum margin).
    pub partner_price_idr: i64,
    /// Margin Ruang Sehat.
    pub margin_idr: i64,
    /// Ongkos kirim.
    pub shipping_fee_idr: i64,
    /// Biaya transaksi yang dibebankan ke pasien.
    pub transaction_fee_idr: i64,
    /// MDR QRIS yang dipotong dari bagian rekanan (nilai terkunci saat bayar, bukan laporan penyedia).
    pub mdr_idr: Option<i64>,
    /// Bagian rekanan = harga rekanan dikurangi MDR.
    pub partner_share_idr: i64,
    /// Total dibayar pasien.
    pub total_idr: i64,
}

/// Harga terkunci `lock_ids`; ID yang tidak ada tidak dikembalikan. Tidak menulis.
pub async fn price_lock_amounts(
    pool: &PgPool,
    lock_ids: &[Uuid],
) -> Result<Vec<LockAmounts>, OrderingError> {
    if lock_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = repo::lock_amounts(pool, lock_ids).await.map_err(repo_err)?;
    Ok(rows
        .into_iter()
        .map(|r| LockAmounts {
            lock_id: r.id,
            order_id: r.patient_order_id,
            partner_price_idr: r.service_partner_total_idr,
            margin_idr: r.service_margin_total_idr,
            shipping_fee_idr: r.shipping_fee_idr,
            transaction_fee_idr: r.transaction_fee_idr,
            mdr_idr: r.expected_mdr_idr,
            partner_share_idr: r.expected_partner_share_idr,
            total_idr: r.total_idr,
        })
        .collect())
}
