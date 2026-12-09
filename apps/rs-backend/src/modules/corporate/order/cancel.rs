//! Pembatalan pesanan oleh HR sebelum dibayar (US-1920, CR-051 P6; `[USER]` Q51-1 = A, KEPUTUSAN-1430, KEPUTUSAN-1434).
//! Modul kritis T1 (penagihan, ADR-015; isolasi tenant ADR-028).
//!
//! `POST /v1/corporate/orders/{corporate_order_id}/cancel`, SATU transaksi `audit::in_audited_tx`:
//! 1. pesanan milik perusahaan lain = `404` `3001` yang sama dengan tidak ada, dicatat di security log (KU-03, AC7);
//! 2. proyeksi invoice berlaku pesanan dikunci lebih dulu, lalu proyeksi pesanan (`FOR UPDATE`). Urutan ini sama dengan
//!    pelunasan dan pembalik di modul penagihan (invoice lalu pesanan), sehingga tidak ada kebuntuan; yang mengunci
//!    lebih dulu menang (AC6). Catatan: KEPUTUSAN-1434 menulis "kunci pesanan lalu invoice"; urutannya dibalik di sini
//!    supaya konsisten dengan `billing::payment` (usulan koreksi dicatat di laporan task);
//! 3. pesanan sudah Dibatalkan = kiriman ulang (KU-05, AC5): transaksi dibatalkan tanpa menulis apa pun, lalu dijawab
//!    pesanan yang sama tanpa event audit baru;
//! 4. status selain Menunggu pembayaran = `409` `3005` (AC3); invoice bukan Terbit/Lewat jatuh tempo (mis. baru saja
//!    dibatalkan Keuangan) = `3005` (AC6); invoice dengan alokasi pembayaran, termasuk sebagian = `409` `3133` (AC4);
//!    perusahaan terhapus bersamaan = `3005` (AC8; sesi perusahaan terhapus, menunggu verifikasi, ditolak, atau nonaktif
//!    sudah ditolak middleware);
//! 5. pesanan → Dibatalkan (pelaku HR, kode alasan `cancelled_by_company`) dan invoice berlaku → Dibatalkan (kode alasan
//!    `order_cancelled`, tanpa invoice pengganti), masing-masing lewat `status_flow` di savepoint; HR wajib anggota aktif
//!    perusahaan (jalur tulis status pesanan);
//! 6. event E-09 `corporate_order_cancelled` dan E-08 `b2b_invoice_cancelled`, bertenant perusahaan, tanpa nominal dan
//!    rekening.
//!
//! Snapshot peserta, harga terkunci, dan baris invoice tidak disentuh (ADR-004): yang berubah hanya riwayat status dan
//! proyeksinya. Tanpa email pembatalan (KEPUTUSAN-1434). Tanpa catatan bebas dari HR: AC tidak meminta alasan.

use super::confirm::ORDER_POLICY;
use super::domain::CorporateOrderStatus;
use super::repo::{self, OrderActor};
use super::service::{self, OrderTransitionError, db_error, require_active};
use crate::modules::corporate::billing::domain::CancelReason;
use crate::modules::corporate::billing::order_cancel::{self, LockedOrderInvoice};
use crate::modules::corporate::billing::service::cancelled_event;
use crate::modules::corporate::error::CorporateError;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, ObjectRef,
    Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::{CorporateScope, corporate_object};
use foundation::{Clock, Uuid};
use observability::security::{self, AccessDenial};
use sqlx::{Connection, PgPool};

/// Pola rute pembatalan (security log; bukan URL berisi ID).
pub(super) const CANCEL_ROUTE: &str = "/v1/corporate/orders/{corporate_order_id}/cancel";
/// Kode alasan pembatalan di riwayat status pesanan (KEPUTUSAN-1434).
pub(super) const CANCELLED_BY_COMPANY: &str = "cancelled_by_company";
const CANCELLED_ACTION: &str = "corporate_order_cancelled";

/// Hasil pembatalan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CancelOutcome {
    /// Pesanan dan invoice berlakunya baru dibatalkan.
    Cancelled,
    /// Pesanan sudah Dibatalkan sebelumnya (KU-05): tanpa efek.
    AlreadyCancelled,
}

/// Galat di dalam transaksi: galat modul, atau pesanan sudah Dibatalkan (diputuskan sesudah transaksi batal).
enum CancelFail {
    Corporate(CorporateError),
    AlreadyCancelled,
}

impl From<CorporateError> for CancelFail {
    fn from(e: CorporateError) -> Self {
        Self::Corporate(e)
    }
}

fn actor(scope: &CorporateScope) -> Result<Actor, CorporateError> {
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

fn code_value(v: &str) -> Result<Value, CorporateError> {
    Value::code(v).map_err(|_| CorporateError::Internal("audit_value"))
}

/// Peta galat jalur tulis status pesanan (TD-352 butir 4).
fn transition_error(e: OrderTransitionError, order_id: Uuid, account_id: Uuid) -> CorporateError {
    match e {
        OrderTransitionError::OrderNotFound => CorporateError::NotFound,
        OrderTransitionError::ActorNotAllowed => {
            security::access_denied(Some(account_id), CANCEL_ROUTE, AccessDenial::RoleNotAllowed);
            CorporateError::Forbidden
        }
        OrderTransitionError::ProjectionMismatch => {
            security::status_projection_mismatch("corporate_order", order_id);
            CorporateError::Internal("status_projection_mismatch")
        }
        OrderTransitionError::Contended | OrderTransitionError::NotAllowed => {
            CorporateError::StatusConflict
        }
        OrderTransitionError::Storage => CorporateError::Database,
    }
}

/// Event E-09 pembatalan pesanan: status asal dan tujuan serta kode alasan; tanpa alamat, nominal, dan peserta.
fn cancelled_order_event(
    actor: Actor,
    context: &AuditContext,
    client_id: Uuid,
    order_id: Uuid,
    version: i32,
) -> Result<AuditEvent, CorporateError> {
    let action =
        Code::new(CANCELLED_ACTION).map_err(|_| CorporateError::Internal("audit_action"))?;
    Ok(AuditEvent::new(
        EventCode::E09,
        action,
        actor,
        ObjectRef::with_uuid(&ORDER_POLICY, order_id).version(version),
    )
    .tenant(client_id)
    .outcome(Outcome::success())
    .context(context)
    .change(FieldChange::new(
        "status",
        Some(code_value(CorporateOrderStatus::AwaitingPayment.as_str())?),
        Some(code_value(CorporateOrderStatus::Cancelled.as_str())?),
    ))
    .change(FieldChange::new(
        "reason_code",
        None,
        Some(code_value(CANCELLED_BY_COMPANY)?),
    )))
}

/// Membatalkan pesanan `order_id` milik perusahaan Aktif pemanggil beserta invoice berlakunya. Lihat dokumentasi modul.
pub(super) async fn cancel(
    pool: &PgPool,
    clock: &dyn Clock,
    scope: &CorporateScope,
    order_id: Uuid,
) -> Result<CancelOutcome, CorporateError> {
    require_active(scope)?;
    let ip = scope.principal().client_ip().ok_or_else(|| {
        tracing::error!(route = CANCEL_ROUTE, "client_ip_missing");
        CorporateError::Internal("client_ip_missing")
    })?;
    let owner = repo::order_owner(pool, order_id).await.map_err(db_error)?;
    let client_id = corporate_object(scope, CANCEL_ROUTE, owner, |c| *c)
        .map_err(|_| CorporateError::NotFound)?;
    let account_id = scope.account_id();
    let correlation_id = scope.principal().correlation_id();
    let tx_actor = actor(scope)?;
    let context = AuditContext::new(
        correlation_id,
        Source::component(SourceComponent::CorporatePortal).ip(ip),
    );
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let invoice: Option<LockedOrderInvoice> =
                order_cancel::lock_current(&mut *conn, client_id, order_id).await?;
            let state = repo::lock_order_state(&mut *conn, client_id, order_id)
                .await
                .map_err(db_error)?
                .ok_or(CorporateError::NotFound)?;
            let status = CorporateOrderStatus::parse(&state.status)
                .ok_or_else(|| service::corrupt("status"))?;
            match status {
                CorporateOrderStatus::Cancelled => return Err(CancelFail::AlreadyCancelled),
                CorporateOrderStatus::AwaitingPayment => {}
                _ => return Err(CorporateError::StatusConflict.into()),
            }
            // Setiap pesanan terkonfirmasi punya invoice (US-1906 AC2, KEPUTUSAN-1321); tanpa invoice = data rusak.
            let invoice = invoice.ok_or(CorporateError::Internal("order_invoice_missing"))?;
            order_cancel::ensure_cancellable(&mut *conn, client_id, &invoice).await?;
            let mut sp = conn.begin().await.map_err(db_error)?;
            let step = service::transition(
                &mut sp,
                order_id,
                client_id,
                CorporateOrderStatus::Cancelled,
                OrderActor::CorporateAdmin(account_id),
                Some(CANCELLED_BY_COMPANY),
                correlation_id,
            )
            .await
            .map_err(|e| transition_error(e, order_id, account_id))?;
            sp.commit().await.map_err(db_error)?;
            if step.version != state.version + 1 {
                return Err(CorporateError::StatusConflict.into());
            }
            let invoice_version = order_cancel::cancel_locked(
                &mut *conn,
                client_id,
                &invoice,
                account_id,
                correlation_id,
                CANCEL_ROUTE,
            )
            .await?;
            let events = vec![
                cancelled_order_event(
                    tx_actor.clone(),
                    &context,
                    client_id,
                    order_id,
                    step.version,
                )?,
                cancelled_event(
                    tx_actor,
                    &context,
                    client_id,
                    invoice.id,
                    invoice_version,
                    invoice.status,
                    CancelReason::OrderCancelled.as_str(),
                )?,
            ];
            Ok((invoice.id, events))
        })
    })
    .await;
    match result {
        Ok(invoice_id) => {
            tracing::info!(
                corporate_order_id = %order_id,
                b2b_invoice_id = %invoice_id,
                "corporate_order_cancelled"
            );
            Ok(CancelOutcome::Cancelled)
        }
        Err(AuditedTxError::Work(CancelFail::AlreadyCancelled)) => {
            Ok(CancelOutcome::AlreadyCancelled)
        }
        Err(AuditedTxError::Work(CancelFail::Corporate(e))) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(CorporateError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(CorporateError::Database),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundation::new_id;

    // trace: TD-352 butir 4 (peta galat jalur tulis status), US-1920 AC6 (kalah bersaing = 3005)
    #[test]
    fn status_write_errors_follow_the_caller_contract() {
        use envelope::ApiError;
        let cases = [
            (OrderTransitionError::OrderNotFound, "3001"),
            (OrderTransitionError::ActorNotAllowed, "2003"),
            (OrderTransitionError::ProjectionMismatch, "9001"),
            (OrderTransitionError::Contended, "3005"),
            (OrderTransitionError::NotAllowed, "3005"),
            (OrderTransitionError::Storage, "9003"),
        ];
        for (e, rc) in cases {
            let label = format!("{e:?}");
            assert_eq!(
                transition_error(e, new_id(), new_id())
                    .response_code()
                    .as_str(),
                rc,
                "{label}"
            );
        }
    }

    // trace: KEPUTUSAN-1434 (kode alasan pembatalan pesanan), ADR-009 butir 7 (daftar izin audit pesanan)
    #[test]
    fn cancel_reason_is_a_valid_code_and_listed_in_the_order_audit_policy() {
        assert!(Code::new(CANCELLED_BY_COMPANY).is_ok());
        assert!(Code::new(CANCELLED_ACTION).is_ok());
        let names: Vec<&str> = ORDER_POLICY.fields().iter().map(|f| f.name()).collect();
        assert!(names.contains(&"reason_code"));
        assert!(!names.contains(&"onsite_address"));
        assert!(ORDER_POLICY.validate().is_ok());
    }
}
