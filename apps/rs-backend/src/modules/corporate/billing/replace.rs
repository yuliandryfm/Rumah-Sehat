//! Pembatalan invoice dan invoice pengganti oleh Keuangan (CR-047 Paket 5a, US-1909 AC2; `[USER]` 2026-12-06 jawaban
//! Q4 = A, KEPUTUSAN-1326, -1327).
//!
//! SATU transaksi `audit::in_audited_tx`:
//! 1. proyeksi invoice dikunci (`FOR UPDATE`); hanya Terbit atau Lewat jatuh tempo (invoice tanpa alokasi pembayaran;
//!    alokasi lahir di Paket 6 dan akan membuat invoice Lunas) yang dapat dibatalkan, selain itu `409` `3005`;
//!    perusahaan yang sudah dihapus lunak ditolak `409` `3125` tanpa efek (TD-443, KEPUTUSAN-1373);
//! 2. status Dibatalkan dengan kode alasan lewat `status_flow` di savepoint;
//! 3. invoice pengganti terbit lewat [`super::service::issue_in_tx`]: nominal dari harga terkunci yang sama, data
//!    perusahaan dan rekening disalin ulang saat itu, jatuh tempo dihitung dari tanggal terbit pengganti, email
//!    `corporate_invoice_issued` ke HR (TD-421 butir 1);
//! 4. event E-08 pembatalan dan penerbitan, bertenant perusahaan.
//!
//! Baris invoice lama tidak pernah diubah (ADR-004): yang berubah hanya riwayat status dan proyeksinya. Status pesanan
//! tidak berubah (tetap Menunggu pembayaran). Otorisasi: kebijakan rute Keuangan, lalu [`super::domain::may_cancel`]
//! (aturan terpisah supaya mudah diganti bila kelak perlu orang kedua).

use super::config::CorporateBilling;
use super::domain::{CANCEL_APPROVAL, CancelReason, InvoiceStatus, may_cancel};
use super::gateway_payment_repo;
use super::payment_repo;
use super::repo::{self, InvoiceActor};
use super::service::{
    self, IssueRequest, IssuedInvoice, cancelled_event, issued_event, transition_error,
};
use crate::modules::corporate::error::CorporateError;
use audit::{Actor, AuditContext, AuditedTxError, Code, Source, SourceComponent, in_audited_tx};
use authz::{AdminSubRole, Principal};
use foundation::{Clock, Uuid};
use sqlx::{Connection, PgPool};
use std::sync::Arc;

/// Pola rute (security log; bukan URL berisi ID).
pub(super) const REPLACE_ROUTE: &str =
    "/backoffice/v1/corporate-invoices/{b2b_invoice_id}/replacement";

/// Hasil pembatalan + pengganti.
pub(super) struct Replacement {
    pub(super) cancelled_invoice_id: Uuid,
    pub(super) invoice: IssuedInvoice,
}

fn actor(principal: &Principal) -> Result<Actor, CorporateError> {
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

/// Membatalkan invoice `invoice_id` dan menerbitkan penggantinya. Lihat dokumentasi modul.
pub(super) async fn replace(
    pool: &PgPool,
    clock: Arc<dyn Clock>,
    billing: &CorporateBilling,
    principal: &Principal,
    invoice_id: Uuid,
    reason: CancelReason,
) -> Result<Replacement, CorporateError> {
    if !may_cancel(
        CANCEL_APPROVAL,
        principal.has_sub_role(AdminSubRole::Finance),
    ) {
        observability::security::access_denied(
            Some(principal.account_id()),
            REPLACE_ROUTE,
            observability::security::AccessDenial::RoleNotAllowed,
        );
        return Err(CorporateError::Forbidden);
    }
    if billing.account().is_none() {
        return Err(CorporateError::BillingInactive);
    }
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!(route = REPLACE_ROUTE, "client_ip_missing");
        CorporateError::Internal("client_ip_missing")
    })?;
    let context = AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    );
    let tx_actor = actor(principal)?;
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    let billing = billing.clone();
    let work_clock = Arc::clone(&clock);
    let result = in_audited_tx(pool, clock.as_ref(), move |conn| {
        Box::pin(async move {
            let locked = repo::lock_invoice(&mut *conn, invoice_id)
                .await
                .map_err(|_| CorporateError::Database)?
                .ok_or(CorporateError::NotFound)?;
            let from = InvoiceStatus::parse(&locked.status)
                .ok_or(CorporateError::Internal("b2b_invoice_row_invalid"))?;
            if !matches!(from, InvoiceStatus::Issued | InvoiceStatus::Overdue) {
                return Err(CorporateError::StatusConflict);
            }
            // KEPUTUSAN-1327, US-1910: invoice dengan alokasi pembayaran hidup (menunggu, Berlaku, pembalik menunggu)
            // tidak dibatalkan; alokasinya dibalik dulu. Proyeksi invoice sudah dikunci, dan alokasi baru mengunci
            // proyeksi yang sama, jadi pemeriksaan ini tidak berlomba (lapis DB: ck_b2b_inv_state_cancel_allocations).
            if payment_repo::live_allocation_total(&mut *conn, locked.id)
                .await
                .map_err(|_| CorporateError::Database)?
                > 0
            {
                return Err(CorporateError::PaymentLiveAllocations);
            }
            // US-1909 AC8 (CR-057): invoice dengan instruksi pembayaran gateway aktif tidak dibatalkan atau diganti
            // sampai instruksi berakhir (lapis DB: ck_b2b_inv_state_cancel_attempt).
            if gateway_payment_repo::live_attempt_exists(&mut *conn, locked.id)
                .await
                .map_err(|_| CorporateError::Database)?
            {
                return Err(CorporateError::PaymentInstructionActive);
            }
            // TD-443 (keputusan orkestrator Q3 = A, KEPUTUSAN-1373): perusahaan yang sudah dihapus lunak tidak mendapat
            // invoice pengganti; ditolak SEBELUM pembatalan sehingga invoice lama tetap berlaku. Baris perusahaan
            // dikunci `FOR SHARE` sampai transaksi selesai, jadi penghapusan bersamaan menunggu.
            match repo::company_deleted(&mut *conn, locked.corporate_client_id)
                .await
                .map_err(|_| CorporateError::Database)?
            {
                Some(false) => {}
                Some(true) => return Err(CorporateError::InvoiceCompanyDeleted),
                None => return Err(CorporateError::Internal("invoice_company_missing")),
            }
            let rs_actor = InvoiceActor::RsAdmin(account_id);
            let mut sp = conn.begin().await.map_err(|_| CorporateError::Database)?;
            let step = service::transition(
                &mut sp,
                locked.id,
                locked.corporate_client_id,
                InvoiceStatus::Cancelled,
                rs_actor,
                Some(reason.as_str()),
                correlation_id,
            )
            .await
            .map_err(|e| transition_error(e, locked.id, account_id, REPLACE_ROUTE))?;
            sp.commit().await.map_err(|_| CorporateError::Database)?;
            if step.version != locked.version + 1 {
                return Err(CorporateError::StatusConflict);
            }
            let invoice = service::issue_in_tx(
                &mut *conn,
                &billing,
                work_clock.as_ref(),
                &IssueRequest {
                    corporate_client_id: locked.corporate_client_id,
                    corporate_order_id: locked.corporate_order_id,
                    replaces_invoice_id: Some(locked.id),
                    actor: rs_actor,
                    correlation_id,
                },
                REPLACE_ROUTE,
            )
            .await?;
            let events = vec![
                cancelled_event(
                    tx_actor.clone(),
                    &context,
                    locked.corporate_client_id,
                    locked.id,
                    step.version,
                    from,
                    reason.as_str(),
                )?,
                issued_event(tx_actor, &context, locked.corporate_client_id, &invoice)?,
            ];
            Ok((
                Replacement {
                    cancelled_invoice_id: locked.id,
                    invoice,
                },
                events,
            ))
        })
    })
    .await;
    match result {
        Ok(r) => {
            tracing::info!(
                cancelled_invoice_id = %r.cancelled_invoice_id,
                b2b_invoice_id = %r.invoice.id,
                reason_code = reason.as_str(),
                "b2b_invoice_replaced"
            );
            Ok(r)
        }
        Err(AuditedTxError::Work(e)) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(CorporateError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(CorporateError::Database),
    }
}
