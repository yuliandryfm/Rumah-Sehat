//! Halaman bayar DOKU tiruan untuk demo (KEPUTUSAN-1773, CR-057 Paket 3). Hanya aktif bila layanan pembayaran dirakit
//! dalam mode simulasi (`CORPORATE_PAYMENT_GATEWAY=simulation`, ditolak di production); di luar itu kedua use case
//! menjawab `404` `3001` seperti rute tidak dikenal.
//!
//! - [`view`]: rincian percobaan untuk halaman bayar tiruan (nomor invoice, metode, nominal, batas waktu, status).
//! - [`simulate`]: pengguna demo memilih hasil pembayaran. Hasil itu **tidak** mengubah status secara langsung:
//!   1. DOKU tiruan mengirim notifikasi berformat DOKU yang ditandatangani HMAC lewat use case penerimaan notifikasi yang
//!      sama dengan rute webhook (`payment::api::DokuSimulation::notify`);
//!   2. berhasil: notifikasi itu diproses `payment::api::NotificationProcessor` yang sama dengan job pekerja (cek status
//!      wajib, lalu penerima kanal korporat [`super::gateway_payment_sink`]); diproses langsung tanpa jeda 60 detik
//!      `[SRC-1129]` supaya demo tidak menunggu. Job yang tetap diantrekan menjadi `AlreadyApplied` bila diproses lagi;
//!   3. gagal atau kedaluwarsa: notifikasinya hanya bukti (`FAILED` Checkout diabaikan `[SRC-1120]`), lalu
//!      [`super::gateway_payment::settle_from_status`] menanyakan status ke penyedia dan menutup percobaan bila status
//!      final bukan dibayar (US-1922 AC6), sehingga HR dapat memilih metode lagi.
//!
//! Kepemilikan: percobaan perusahaan lain = `404` `3001` yang sama dengan tidak ada (ADR-028, `authz::corporate_object`).

use super::gateway_payment::{self as svc, AttemptView};
use super::gateway_payment_config::CorporatePayments;
use super::gateway_payment_domain::AttemptStatus;
use super::gateway_payment_repo::{self as repo, AttemptWithInvoice};
use super::read::require_active;
use crate::modules::corporate::error::CorporateError;
use crate::modules::payment::api as payment_api;
use crate::modules::payment::api::{
    DokuSimulation, GatewayOrderRef, ProcessOutcome, SIMULATION_PROVIDER, SimulatedOutcome,
    SinkOutcome,
};
use authz::{CorporateScope, corporate_object};
use foundation::{Clock, Idr, Uuid};
use sqlx::PgPool;

/// Pola rute (security log).
pub(super) const SIMULATION_ROUTE: &str = "/v1/corporate/payment-simulations/{gateway_order_ref}";
/// Pola rute hasil simulasi.
pub(super) const OUTCOME_ROUTE: &str =
    "/v1/corporate/payment-simulations/{gateway_order_ref}/outcomes";

/// Rincian halaman bayar tiruan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SimulationView {
    pub(super) gateway_order_ref: String,
    pub(super) invoice_id: Uuid,
    pub(super) invoice_number: String,
    /// Nama metode yang dilihat HR di daftar metode (tarif terkunci), bukan turunan kode metode (TD-1741).
    pub(super) method_display_name: String,
    pub(super) attempt: AttemptView,
}

fn simulation(payments: Option<&CorporatePayments>) -> Result<&DokuSimulation, CorporateError> {
    payments
        .and_then(CorporatePayments::simulation)
        .ok_or(CorporateError::NotFound)
}

/// Percobaan simulasi milik perusahaan pemanggil; selain itu `404`.
async fn owned(
    pool: &PgPool,
    scope: &CorporateScope,
    raw_ref: &str,
    route: &'static str,
) -> Result<(GatewayOrderRef, AttemptWithInvoice), CorporateError> {
    require_active(scope)?;
    let reference = GatewayOrderRef::parse(raw_ref).map_err(|_| CorporateError::NotFound)?;
    let found = repo::attempt_by_order_ref(pool, reference.as_str())
        .await
        .map_err(svc::db)?
        // Percobaan DOKU sungguhan tidak pernah dapat "dibayar" lewat halaman tiruan.
        .filter(|a| a.gateway_provider == SIMULATION_PROVIDER);
    let attempt = corporate_object(scope, route, found, |a| a.row.corporate_client_id)
        .map_err(|_| CorporateError::NotFound)?;
    Ok((reference, attempt))
}

async fn to_view(
    pool: &PgPool,
    a: &AttemptWithInvoice,
    clock: &dyn Clock,
) -> Result<SimulationView, CorporateError> {
    // Nama metode dari tarif terkunci lewat api modul pembayaran (pemilik `payment_method_fee`); FK menjamin ada.
    let mut conn = pool.acquire().await.map_err(svc::db)?;
    let method_display_name =
        payment_api::locked_method_display_name(&mut conn, a.row.payment_method_fee_id)
            .await
            .map_err(svc::db)?
            .ok_or(CorporateError::Internal("locked_fee_missing"))?;
    Ok(SimulationView {
        gateway_order_ref: a.row.gateway_order_ref.clone(),
        invoice_id: a.row.b2b_invoice_id,
        invoice_number: a.invoice_number.clone(),
        method_display_name,
        attempt: svc::view(&a.row, clock.now())?,
    })
}

/// Rincian halaman bayar tiruan untuk referensi `KP-` milik perusahaan pemanggil.
pub(super) async fn view(
    pool: &PgPool,
    clock: &dyn Clock,
    payments: Option<&CorporatePayments>,
    scope: &CorporateScope,
    raw_ref: &str,
) -> Result<SimulationView, CorporateError> {
    simulation(payments)?;
    let (_, attempt) = owned(pool, scope, raw_ref, SIMULATION_ROUTE).await?;
    to_view(pool, &attempt, clock).await
}

/// Menjalankan hasil pembayaran pilihan pengguna demo lewat jalur notifikasi dan cek status yang sama dengan DOKU asli.
/// Hanya untuk percobaan yang masih menunggu pembayaran (`instruction_issued`, belum lewat masa berlaku); selain itu
/// `409` `3005`. `outcome` berisi hasil pembacaan isian; galatnya baru dikembalikan setelah kepemilikan diperiksa, supaya
/// referensi perusahaan lain selalu `404` `3001` (ADR-028).
pub(super) async fn simulate(
    pool: &PgPool,
    clock: &dyn Clock,
    payments: Option<&CorporatePayments>,
    scope: &CorporateScope,
    raw_ref: &str,
    outcome: Result<SimulatedOutcome, CorporateError>,
) -> Result<SimulationView, CorporateError> {
    let sim = simulation(payments)?;
    let payments = payments.ok_or(CorporateError::NotFound)?;
    let (reference, attempt) = owned(pool, scope, raw_ref, OUTCOME_ROUTE).await?;
    let outcome = outcome?;
    let status = svc::effective(
        svc::parse_status(&attempt.row.status)?,
        attempt.row.expires_at,
        clock.now(),
    );
    if status != AttemptStatus::InstructionIssued {
        return Err(CorporateError::StatusConflict);
    }
    let ingested = sim
        .notify(clock, &reference, Idr::new(attempt.row.amount_idr), outcome)
        .await
        .map_err(|_| CorporateError::Database)?;
    tracing::info!(
        b2b_payment_attempt_id = %attempt.row.id,
        outcome = match outcome {
            SimulatedOutcome::Paid => "paid",
            SimulatedOutcome::Failed => "failed",
            SimulatedOutcome::Expired => "expired",
        },
        "corporate_payment_simulation_outcome"
    );
    match outcome {
        SimulatedOutcome::Paid => {
            match payments.processor().process(ingested.notification_id).await {
                ProcessOutcome::Delivered {
                    outcome: SinkOutcome::Applied | SinkOutcome::AlreadyApplied,
                    ..
                } => {}
                ProcessOutcome::RetryLater(_) => return Err(CorporateError::Database),
                _ => return Err(CorporateError::Internal("simulation_not_applied")),
            }
        }
        SimulatedOutcome::Failed | SimulatedOutcome::Expired => {
            svc::settle_from_status(
                pool,
                clock,
                payments,
                scope.principal().correlation_id(),
                svc::hr_context(scope, OUTCOME_ROUTE)?,
                &attempt.row,
            )
            .await?;
        }
    }
    let (_, after) = owned(pool, scope, raw_ref, OUTCOME_ROUTE).await?;
    to_view(pool, &after, clock).await
}
