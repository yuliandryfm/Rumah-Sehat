//! Sisi invoice pembatalan pesanan oleh HR (US-1920 AC1, AC4, AC6; CR-051 P6, KEPUTUSAN-1434). Dipanggil
//! `order::cancel` di dalam `audit::in_audited_tx` miliknya; modul ini tidak membuka transaksi sendiri.
//!
//! Urutan kunci sama dengan modul penagihan (alokasi, keputusan alokasi, dan pembalik mengunci proyeksi invoice lalu
//! menulis status pesanan; `payment.rs`): **proyeksi invoice berlaku dikunci lebih dulu** ([`lock_current`]), baru
//! proyeksi pesanan dikunci pemanggil. Urutan yang sama mencegah kebuntuan (deadlock) antara pembatalan pesanan dan
//! pelunasan yang berjalan bersamaan; yang mengunci lebih dulu menang, yang lain melihat status terbaru lalu ditolak
//! (AC6).
//!
//! Invoice berlaku = ujung rantai pengganti (sama dengan detail pesanan, `repo::current_invoice`), sehingga bila
//! Keuangan sudah menerbitkan invoice pengganti, invoice pengganti itulah yang dibatalkan (AC6). Invoice dibatalkan
//! dengan kode alasan `order_cancelled` tanpa invoice pengganti, oleh pelaku HR khusus jalur ini
//! ([`InvoiceActor::CorporateAdminCancellingOrder`]); baris invoice tidak pernah diubah (ADR-004).

use super::domain::{CancelReason, InvoiceStatus};
use super::gateway_payment_repo;
use super::payment_repo;
use super::repo::{self, InvoiceActor};
use super::service::{self, transition_error};
use crate::modules::corporate::error::CorporateError;
use foundation::{CorrelationId, Uuid};
use sqlx::{Connection, PgConnection};

/// Invoice berlaku pesanan yang sudah dikunci (`FOR UPDATE` proyeksinya) di transaksi pemanggil.
#[derive(Debug, Clone, Copy)]
pub(in crate::modules::corporate) struct LockedOrderInvoice {
    pub(in crate::modules::corporate) id: Uuid,
    pub(in crate::modules::corporate) status: InvoiceStatus,
    pub(in crate::modules::corporate) version: i32,
}

fn db(_: sqlx::Error) -> CorporateError {
    // Pesan sqlx dapat memuat isi baris (DETAIL); tidak diteruskan (TD-03).
    CorporateError::Database
}

/// Mengunci proyeksi invoice berlaku pesanan `order_id` milik `client_id`. `None` = pesanan tanpa invoice (hanya pesanan
/// lama sebelum penagihan aktif; pemanggil menolaknya).
pub(in crate::modules::corporate) async fn lock_current(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Option<LockedOrderInvoice>, CorporateError> {
    let Some(row) = repo::lock_current_invoice(&mut *conn, client_id, order_id)
        .await
        .map_err(db)?
    else {
        return Ok(None);
    };
    let status = InvoiceStatus::parse(&row.status).ok_or_else(|| {
        tracing::error!(error = "invoice_status", "b2b_invoice_row_invalid");
        CorporateError::Internal("b2b_invoice_row_invalid")
    })?;
    Ok(Some(LockedOrderInvoice {
        id: row.id,
        status,
        version: row.version,
    }))
}

/// Pemeriksaan invoice yang sudah dikunci sebelum pesanan dibatalkan (US-1920 AC3, AC4, AC8):
/// - hanya Terbit atau Lewat jatuh tempo; Lunas atau Dibatalkan = `409` `3005` (kalah dari transisi yang tersimpan lebih
///   dulu, misalnya Keuangan baru saja membatalkan invoice ini dan menerbitkan pengganti);
/// - invoice dengan alokasi pembayaran hidup (menunggu persetujuan, Berlaku, pembalik menunggu; termasuk sebagian) =
///   `409` `3133`: uang yang sudah diterima butuh refund (KEPUTUSAN-1434, PT-63). Alokasi baru mengunci proyeksi yang
///   sama, jadi pemeriksaan ini tidak berlomba (lapis DB: `ck_b2b_inv_state_cancel_allocations`);
/// - perusahaan yang sudah dihapus lunak = `409` `3005`. Middleware sudah menolak sesi HR perusahaan terhapus; ini hanya
///   untuk penghapusan yang terjadi bersamaan. Baris perusahaan dikunci `FOR SHARE` sampai transaksi selesai (pola
///   `replace.rs`, TD-443).
pub(in crate::modules::corporate) async fn ensure_cancellable(
    conn: &mut PgConnection,
    client_id: Uuid,
    invoice: &LockedOrderInvoice,
) -> Result<(), CorporateError> {
    if !matches!(
        invoice.status,
        InvoiceStatus::Issued | InvoiceStatus::Overdue
    ) {
        return Err(CorporateError::StatusConflict);
    }
    if payment_repo::live_allocation_total(&mut *conn, invoice.id)
        .await
        .map_err(db)?
        > 0
    {
        return Err(CorporateError::OrderHasPayment);
    }
    // US-1920 AC10 (CR-057): selama instruksi pembayaran gateway aktif, pesanan tidak dibatalkan (dana bisa sedang
    // masuk). Lapis DB: ck_b2b_inv_state_cancel_attempt.
    if gateway_payment_repo::live_attempt_exists(&mut *conn, invoice.id)
        .await
        .map_err(db)?
    {
        return Err(CorporateError::PaymentInstructionActive);
    }
    match repo::company_deleted(&mut *conn, client_id)
        .await
        .map_err(db)?
    {
        Some(false) => Ok(()),
        Some(true) => Err(CorporateError::StatusConflict),
        None => Err(CorporateError::Internal("invoice_company_missing")),
    }
}

/// Membatalkan invoice yang sudah dikunci dan diperiksa [`ensure_cancellable`], di savepoint, dengan kode alasan
/// `order_cancelled` dan pelaku HR jalur pembatalan pesanan. Mengembalikan versi status baru. Versi yang tidak
/// berurutan dengan kunci = `3005`.
pub(in crate::modules::corporate) async fn cancel_locked(
    conn: &mut PgConnection,
    client_id: Uuid,
    invoice: &LockedOrderInvoice,
    account_id: Uuid,
    correlation_id: CorrelationId,
    route: &'static str,
) -> Result<i32, CorporateError> {
    let mut sp = conn.begin().await.map_err(db)?;
    let step = service::transition(
        &mut sp,
        invoice.id,
        client_id,
        InvoiceStatus::Cancelled,
        InvoiceActor::CorporateAdminCancellingOrder(account_id),
        Some(CancelReason::OrderCancelled.as_str()),
        correlation_id,
    )
    .await
    .map_err(|e| transition_error(e, invoice.id, account_id, route))?;
    sp.commit().await.map_err(db)?;
    if step.version != invoice.version + 1 {
        return Err(CorporateError::StatusConflict);
    }
    Ok(step.version)
}
