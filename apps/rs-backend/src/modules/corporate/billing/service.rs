//! Penerbitan invoice B2B di transaksi pemanggil (CR-047 Paket 5a, US-1906 AC2, US-1909 AC1-AC2) dan pembacaan invoice
//! berlaku pesanan untuk HR.
//!
//! [`issue_in_tx`] dipanggil di dalam `audit::in_audited_tx` pemanggil (konfirmasi pesanan dan invoice pengganti):
//! 1. invoice atas nama klinik pelaksana tanpa rekening tujuan (US-1909 AC1, AC7; ADR-036 butir 3): identitas klinik
//!    disalin ke `b2b_invoice_issuer` di transaksi yang sama; rekening dari konfigurasi tidak dipakai lagi (dulu
//!    KEPUTUSAN-1321/1324, kini hanya untuk jalur transfer manual US-1910 yang tidak dipakai korporat);
//! 2. salinan data perusahaan dan nominal harga terkunci (KEPUTUSAN-1323, AB-81); trigger database memeriksa ulang
//!    nominal terhadap harga terkunci;
//! 3. nomor `IV-YYMMDD-XXXXXX` acak di savepoint, dibangkitkan ulang saat bentrok (KEPUTUSAN-1320, skema fisik §8);
//! 4. satu baris invoice tanpa peserta (AB-87);
//! 5. status versi 1 Terbit lewat `status_flow` di savepoint (ADR-008);
//! 6. email `corporate_invoice_issued` ke semua HR aktif lewat `notification::api::enqueue_corporate` di transaksi
//!    yang sama (TD-421 butir 1, KEPUTUSAN-1291). Satu kali per invoice karena fungsi ini hanya berjalan sekali per
//!    invoice baru: konfirmasi ulangan (KU-05) dan pihak yang kalah bersaing tidak pernah sampai ke sini (TD-421
//!    butir 4, KEPUTUSAN-1328). Nol penerima dicatat di log tanpa PII (TD-422, KEPUTUSAN-1329).
//!
//! Event audit E-08 disusun [`issued_event`]; pemanggil memasukkannya ke daftar event transaksinya.

use super::config::CorporateBilling;
use super::domain::{
    CancelReason, InvoiceActorKind, InvoiceRules, InvoiceStatus, actor_may, actor_may_from,
    due_date, effective_status, invoice_number, wib_date,
};
use super::repo::{
    self, INVOICE_NUMBER_UNIQUE, InvoiceActor, InvoiceRepoError, InvoiceStatusStore, IssuerSource,
    NewInvoice,
};
use crate::modules::catalog::api as catalog;
use crate::modules::corporate::error::CorporateError;
use crate::modules::notification::api::{CorporateNotificationEvent, enqueue_corporate};
use audit::{
    Actor, AuditContext, AuditEvent, Code, EventCode, FieldChange, FieldRule, ObjectPolicy,
    ObjectRef, Outcome, Value,
};
use foundation::{Clock, CorrelationId, Idr, Uuid, new_id};
use sqlx::{Connection, PgConnection, PgPool, Postgres, Transaction};
use status_flow::{StatusStore, Step, TransitionError};
use time::{Date, OffsetDateTime};

/// Percobaan nomor invoice saat bentrok (skema fisik §8: paling banyak 5).
const NUMBER_ATTEMPTS: usize = 5;

/// Kebijakan audit objek invoice (daftar izin before/after, ADR-009 butir 7). Klinik penerbit hanya ID-nya; NPWP, nama,
/// dan alamat perusahaan maupun klinik tidak terdaftar sehingga pustaka menolak event yang mencoba
/// mencatatnya. Nomor invoice tidak dicatat (memuat deret 6 digit tanggal, PRD §7.3); ID objek cukup.
pub(super) static INVOICE_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "b2b_invoice",
    &[
        FieldRule::value("status"),
        FieldRule::value("corporate_order_id"),
        FieldRule::value("replaces_invoice_id"),
        FieldRule::value("total_idr"),
        FieldRule::value("payment_term_days"),
        FieldRule::value("reason_code"),
        FieldRule::value("issuer_partner_id"),
    ],
);

/// Permintaan penerbitan satu invoice.
pub(in crate::modules::corporate) struct IssueRequest {
    pub(in crate::modules::corporate) corporate_client_id: Uuid,
    pub(in crate::modules::corporate) corporate_order_id: Uuid,
    /// Invoice lama yang digantikan (sudah Dibatalkan di transaksi yang sama); `None` = invoice asli.
    pub(in crate::modules::corporate) replaces_invoice_id: Option<Uuid>,
    pub(in crate::modules::corporate) actor: InvoiceActor,
    pub(in crate::modules::corporate) correlation_id: CorrelationId,
}

/// Invoice yang baru terbit.
#[derive(Debug, Clone)]
pub(in crate::modules::corporate) struct IssuedInvoice {
    pub(in crate::modules::corporate) id: Uuid,
    pub(in crate::modules::corporate) number: String,
    pub(in crate::modules::corporate) corporate_order_id: Uuid,
    pub(in crate::modules::corporate) replaces_invoice_id: Option<Uuid>,
    pub(in crate::modules::corporate) issue_date: Date,
    pub(in crate::modules::corporate) due_date: Date,
    pub(in crate::modules::corporate) payment_term_days: u16,
    pub(in crate::modules::corporate) total_idr: i64,
    /// Klinik penerbit (US-1909 AC1).
    issuer_partner_id: Uuid,
}

/// Galat jalur tulis status invoice.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::modules::corporate) enum InvoiceTransitionError {
    /// Transisi tidak sah dari status terkini.
    NotAllowed,
    /// Kalah bersaing berulang kali.
    Contended,
    /// Invoice tidak ada atau milik perusahaan lain.
    InvoiceNotFound,
    /// Pelaku tidak boleh melakukan transisi ini (KEPUTUSAN-1325).
    ActorNotAllowed,
    /// Proyeksi menyimpang dari riwayat (ADR-008 butir 4).
    ProjectionMismatch,
    /// Galat database atau baris rusak.
    Storage,
}

/// Peta galat jalur tulis status invoice ke galat modul (pola TD-352 butir 4).
pub(in crate::modules::corporate) fn transition_error(
    e: InvoiceTransitionError,
    invoice_id: Uuid,
    account_id: Uuid,
    route: &'static str,
) -> CorporateError {
    use observability::security::{self, AccessDenial};
    match e {
        InvoiceTransitionError::InvoiceNotFound => CorporateError::NotFound,
        InvoiceTransitionError::ActorNotAllowed => {
            security::access_denied(Some(account_id), route, AccessDenial::RoleNotAllowed);
            CorporateError::Forbidden
        }
        InvoiceTransitionError::ProjectionMismatch => {
            security::status_projection_mismatch("b2b_invoice", invoice_id);
            CorporateError::Internal("status_projection_mismatch")
        }
        InvoiceTransitionError::Contended | InvoiceTransitionError::NotAllowed => {
            CorporateError::StatusConflict
        }
        InvoiceTransitionError::Storage => CorporateError::Database,
    }
}

/// Satu transisi status invoice di transaksi pemanggil lewat `status_flow` dengan [`InvoiceRules`]. Versi 1 = invoice
/// baru. `reason_code` hanya untuk Dibatalkan (CHECK database).
pub(in crate::modules::corporate) async fn transition(
    tx: &mut Transaction<'_, Postgres>,
    invoice_id: Uuid,
    corporate_client_id: Uuid,
    to: InvoiceStatus,
    actor: InvoiceActor,
    reason_code: Option<&'static str>,
    correlation_id: CorrelationId,
) -> Result<Step<InvoiceStatus>, InvoiceTransitionError> {
    if !actor_may(to, actor.kind()) {
        return Err(InvoiceTransitionError::ActorNotAllowed);
    }
    // KEPUTUSAN-1434: pelaku HR jalur pembatalan pesanan hanya membatalkan dengan alasan `order_cancelled`.
    if actor.kind() == InvoiceActorKind::CorporateAdminCancellingOrder
        && reason_code != Some(CancelReason::OrderCancelled.as_str())
    {
        return Err(InvoiceTransitionError::ActorNotAllowed);
    }
    let mut store = InvoiceStatusStore {
        conn: &mut *tx,
        invoice_id,
        corporate_client_id,
        event_id: new_id(),
        actor,
        reason_code,
        correlation_id,
    };
    // Tujuan Terbit: pelaku dibedakan menurut status asal (Lunas → Terbit hanya admin Ruang Sehat, KEPUTUSAN-1549).
    // Bila status berubah setelah dibaca, `status_flow` menilai ulang transisinya.
    if to == InvoiceStatus::Issued {
        let from = store.current().await.map_err(|e| match e {
            InvoiceRepoError::NotFound => InvoiceTransitionError::InvoiceNotFound,
            InvoiceRepoError::Corrupt | InvoiceRepoError::Database => {
                InvoiceTransitionError::Storage
            }
        })?;
        if !actor_may_from(from.map(|c| c.status), to, actor.kind()) {
            return Err(InvoiceTransitionError::ActorNotAllowed);
        }
    }
    status_flow::transition(&mut store, &InvoiceRules, to)
        .await
        .map_err(|e| match e {
            TransitionError::NotAllowed { .. } => InvoiceTransitionError::NotAllowed,
            TransitionError::Contended => InvoiceTransitionError::Contended,
            TransitionError::ProjectionMismatch => InvoiceTransitionError::ProjectionMismatch,
            TransitionError::Store(InvoiceRepoError::NotFound) => {
                InvoiceTransitionError::InvoiceNotFound
            }
            TransitionError::VersionOverflow
            | TransitionError::Store(InvoiceRepoError::Corrupt | InvoiceRepoError::Database) => {
                InvoiceTransitionError::Storage
            }
        })
}

fn db(_: sqlx::Error) -> CorporateError {
    // Pesan sqlx dapat memuat isi baris (DETAIL, termasuk NPWP salinan); tidak diteruskan (TD-03).
    CorporateError::Database
}

fn is_constraint(e: &sqlx::Error, name: &str) -> bool {
    e.as_database_error()
        .and_then(|d| d.constraint())
        .is_some_and(|c| c == name)
}

/// Menerbitkan satu invoice di transaksi pemanggil. Lihat dokumentasi modul. `clock` = jam server untuk waktu terbit
/// dan job email (KEPUTUSAN-131); `route` hanya untuk security log.
pub(in crate::modules::corporate) async fn issue_in_tx(
    conn: &mut PgConnection,
    billing: &CorporateBilling,
    clock: &dyn Clock,
    req: &IssueRequest,
    route: &'static str,
) -> Result<IssuedInvoice, CorporateError> {
    let company = repo::company_snapshot(&mut *conn, req.corporate_client_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::Internal("invoice_company_missing"))?;
    let amounts = repo::lock_amounts(&mut *conn, req.corporate_client_id, req.corporate_order_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::Internal("invoice_price_lock_missing"))?;
    let lock = repo::issuer_lock(&mut *conn, req.corporate_client_id, req.corporate_order_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::Internal("invoice_issuer_missing"))?;
    let partner =
        catalog::corporate_invoice_issuer(&mut *conn, lock.partner_id, lock.partner_tax_profile_id)
            .await
            .map_err(|_| CorporateError::Database)?
            .ok_or(CorporateError::Internal("invoice_issuer_missing"))?;
    let issuer = IssuerSource {
        partner_id: lock.partner_id,
        legal_name: partner.legal_name,
        address_line: partner.address_line,
        city_name: partner.city_name,
        province_name: partner.province_name,
        postal_code: partner.postal_code,
        npwp: partner.npwp,
    };
    let issued_at: OffsetDateTime = clock.now();
    let issue_date = wib_date(issued_at);
    let term = billing.payment_term_days();
    let due = due_date(issue_date, term).ok_or(CorporateError::Internal("invoice_due_date"))?;
    let invoice_id = new_id();
    let created_by = req
        .actor
        .account_id()
        .ok_or(CorporateError::Internal("invoice_actor"))?;
    let mut number = None;
    for _ in 0..NUMBER_ATTEMPTS {
        let mut random = [0u8; 6];
        crypto::fill_random(&mut random).map_err(|_| CorporateError::Internal("invoice_rng"))?;
        let candidate = invoice_number(issue_date, random);
        // Savepoint: bentrok nomor hanya membatalkan sisipan ini, bukan transaksi pemanggil.
        let mut sp = conn.begin().await.map_err(db)?;
        let inserted = repo::insert_invoice(
            &mut sp,
            &NewInvoice {
                id: invoice_id,
                created_by,
                invoice_number: &candidate,
                corporate_client_id: req.corporate_client_id,
                corporate_order_id: req.corporate_order_id,
                replaces_invoice_id: req.replaces_invoice_id,
                issued_at,
                issue_date,
                payment_term_days: i32::from(term),
                due_date: due,
                company: &company,
                amounts: &amounts,
            },
        )
        .await;
        match inserted {
            Ok(()) => {
                sp.commit().await.map_err(db)?;
                number = Some(candidate);
                break;
            }
            Err(e) if is_constraint(&e, INVOICE_NUMBER_UNIQUE) => {
                sp.rollback().await.map_err(db)?;
            }
            Err(e) => {
                let what = e
                    .as_database_error()
                    .and_then(|d| d.constraint())
                    .map(str::to_owned);
                // Nama constraint saja (bukan DETAIL) membantu operator; nilai baris tidak dicatat.
                tracing::error!(
                    constraint = what.as_deref().unwrap_or("-"),
                    "b2b_invoice_insert_failed"
                );
                return Err(CorporateError::Database);
            }
        }
    }
    let number = number.ok_or(CorporateError::Internal("invoice_number_exhausted"))?;
    repo::insert_issuer(
        &mut *conn,
        new_id(),
        created_by,
        invoice_id,
        req.corporate_client_id,
        &issuer,
    )
    .await
    .map_err(|e| {
        let what = e
            .as_database_error()
            .and_then(|d| d.constraint())
            .map(str::to_owned);
        tracing::error!(
            constraint = what.as_deref().unwrap_or("-"),
            "b2b_invoice_issuer_insert_failed"
        );
        CorporateError::Database
    })?;
    repo::insert_line(&mut *conn, new_id(), created_by, invoice_id, &amounts)
        .await
        .map_err(db)?;
    let mut sp = conn.begin().await.map_err(db)?;
    let step = transition(
        &mut sp,
        invoice_id,
        req.corporate_client_id,
        InvoiceStatus::Issued,
        req.actor,
        None,
        req.correlation_id,
    )
    .await
    .map_err(|e| transition_error(e, invoice_id, created_by, route))?;
    sp.commit().await.map_err(db)?;
    if step.version != 1 {
        return Err(CorporateError::Internal("invoice_status_not_initial"));
    }
    let report = enqueue_corporate(
        &mut *conn,
        CorporateNotificationEvent::InvoiceIssued,
        req.corporate_client_id,
        invoice_id,
        clock,
    )
    .await
    .map_err(|_| CorporateError::Internal("invoice_notification"))?;
    if report.enqueued == 0 {
        // TD-422: invoice tetap terbit; operator perlu tahu tidak ada HR penerima. Tanpa PII (hanya ID).
        tracing::warn!(
            b2b_invoice_id = %invoice_id,
            corporate_client_id = %req.corporate_client_id,
            duplicates = report.duplicates,
            "corporate_invoice_issued_without_email_recipients"
        );
    }
    Ok(IssuedInvoice {
        id: invoice_id,
        number,
        corporate_order_id: req.corporate_order_id,
        replaces_invoice_id: req.replaces_invoice_id,
        issue_date,
        due_date: due,
        payment_term_days: term,
        total_idr: amounts.total_idr,
        issuer_partner_id: issuer.partner_id,
    })
}

fn code_value(v: &str) -> Result<Value, CorporateError> {
    Value::code(v).map_err(|_| CorporateError::Internal("audit_value"))
}

fn action(name: &str) -> Result<Code, CorporateError> {
    Code::new(name).map_err(|_| CorporateError::Internal("audit_action"))
}

/// Event E-08 `b2b_invoice_issued` (PRD §7.1 E-08: penagihan/pembayaran) bertenant perusahaan: status, pesanan,
/// invoice yang digantikan, total, jangka jatuh tempo, dan ID klinik penerbit (tanpa rekening, US-1909 AC7).
pub(in crate::modules::corporate) fn issued_event(
    actor: Actor,
    context: &AuditContext,
    client_id: Uuid,
    invoice: &IssuedInvoice,
) -> Result<AuditEvent, CorporateError> {
    let mut e = AuditEvent::new(
        EventCode::E08,
        action("b2b_invoice_issued")?,
        actor,
        ObjectRef::with_uuid(&INVOICE_POLICY, invoice.id).version(1),
    )
    .tenant(client_id)
    .outcome(Outcome::success())
    .context(context)
    .change(FieldChange::new(
        "status",
        None,
        Some(code_value(InvoiceStatus::Issued.as_str())?),
    ))
    .change(FieldChange::new(
        "corporate_order_id",
        None,
        Some(Value::Uuid(invoice.corporate_order_id)),
    ))
    .change(FieldChange::new(
        "total_idr",
        None,
        Some(Value::Idr(Idr::new(invoice.total_idr))),
    ))
    .change(FieldChange::new(
        "payment_term_days",
        None,
        Some(Value::Int(i64::from(invoice.payment_term_days))),
    ))
    .change(FieldChange::new(
        "issuer_partner_id",
        None,
        Some(Value::Uuid(invoice.issuer_partner_id)),
    ));
    if let Some(old) = invoice.replaces_invoice_id {
        e = e.change(FieldChange::new(
            "replaces_invoice_id",
            None,
            Some(Value::Uuid(old)),
        ));
    }
    Ok(e)
}

/// Event E-08 `b2b_invoice_cancelled`: status sebelum dan sesudah serta kode alasan (KEPUTUSAN-1326).
pub(in crate::modules::corporate) fn cancelled_event(
    actor: Actor,
    context: &AuditContext,
    client_id: Uuid,
    invoice_id: Uuid,
    version: i32,
    from: InvoiceStatus,
    reason_code: &str,
) -> Result<AuditEvent, CorporateError> {
    Ok(AuditEvent::new(
        EventCode::E08,
        action("b2b_invoice_cancelled")?,
        actor,
        ObjectRef::with_uuid(&INVOICE_POLICY, invoice_id).version(version),
    )
    .tenant(client_id)
    .outcome(Outcome::success())
    .context(context)
    .change(FieldChange::new(
        "status",
        Some(code_value(from.as_str())?),
        Some(code_value(InvoiceStatus::Cancelled.as_str())?),
    ))
    .change(FieldChange::new(
        "reason_code",
        None,
        Some(code_value(reason_code)?),
    )))
}

/// Invoice berlaku pesanan untuk HR (nomor, status, tanggal terbit, jatuh tempo, total).
pub(in crate::modules::corporate) struct CurrentInvoiceView {
    pub(in crate::modules::corporate) id: Uuid,
    pub(in crate::modules::corporate) number: String,
    pub(in crate::modules::corporate) status: InvoiceStatus,
    pub(in crate::modules::corporate) issue_date: Date,
    pub(in crate::modules::corporate) due_date: Date,
    pub(in crate::modules::corporate) total_idr: i64,
}

/// Invoice berlaku pesanan `order_id` milik perusahaan `client_id` (sudah diperiksa pemanggil), bila ada. Status
/// dibaca seperti daftar invoice: Terbit yang jatuh temponya sudah lewat pada `today` (WIB) = Lewat jatuh tempo
/// (KEPUTUSAN-1371).
pub(in crate::modules::corporate) async fn current_invoice(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
    today: Date,
) -> Result<Option<CurrentInvoiceView>, CorporateError> {
    repo::current_invoice(pool, client_id, order_id)
        .await
        .map_err(db)?
        .map(|r| {
            Ok(CurrentInvoiceView {
                id: r.id,
                status: effective_status(
                    InvoiceStatus::parse(&r.status).ok_or_else(|| {
                        tracing::error!(error = "invoice_status", "b2b_invoice_row_invalid");
                        CorporateError::Internal("b2b_invoice_row_invalid")
                    })?,
                    r.due_date,
                    today,
                ),
                number: r.invoice_number,
                issue_date: r.issue_date,
                due_date: r.due_date,
                total_idr: r.total_idr,
            })
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: ADR-009 butir 7, ADR-005 (rekening hanya 4 digit terakhir), DD A20 (NPWP Terbatas tidak di audit)
    #[test]
    fn invoice_audit_policy_never_lists_company_identity_fields() {
        let names: Vec<&str> = INVOICE_POLICY.fields().iter().map(|f| f.name()).collect();
        for banned in [
            "company_npwp",
            "npwp",
            "company_legal_name",
            "company_office_address",
            "invoice_number",
        ] {
            assert!(!names.contains(&banned), "{banned}");
        }
        assert!(INVOICE_POLICY.validate().is_ok());
    }

    // trace: TD-352 butir 4 (pola peta galat jalur tulis status)
    #[test]
    fn invoice_status_write_errors_map_to_codes() {
        use envelope::ApiError;
        for (e, rc) in [
            (InvoiceTransitionError::InvoiceNotFound, "3001"),
            (InvoiceTransitionError::ActorNotAllowed, "2003"),
            (InvoiceTransitionError::ProjectionMismatch, "9001"),
            (InvoiceTransitionError::Contended, "3005"),
            (InvoiceTransitionError::NotAllowed, "3005"),
            (InvoiceTransitionError::Storage, "9003"),
        ] {
            let label = format!("{e:?}");
            assert_eq!(
                transition_error(e, new_id(), new_id(), "/x")
                    .response_code()
                    .as_str(),
                rc,
                "{label}"
            );
        }
    }

    // trace: TD-872 butir 2, US-1909 AC1 (alamat penerbit dari batas sumber terpanjang muat di ck_b2b_inv_issuer_address)
    #[test]
    fn longest_partner_address_fits_the_issuer_copy() {
        // Batas sumber rekanan (ck_partner_*_length, diukur setelah btrim): baris alamat 500, kota 100, provinsi 100, kode
        // pos 16 tanpa btrim. Huruf beraksen dua byte memastikan yang dihitung karakter, bukan byte; spasi tepi dibuang.
        let s = IssuerSource {
            partner_id: new_id(),
            legal_name: "Klinik Uji".into(),
            address_line: format!("  {}\t", "\u{e9}".repeat(500)),
            city_name: format!(" {} ", "K".repeat(100)),
            province_name: format!("{} ", "P".repeat(100)),
            postal_code: Some("9".repeat(16)),
            npwp: None,
        };
        let a = s.address();
        assert_eq!(a.chars().count(), 721);
        assert!(a.chars().count() <= 800, "ck_b2b_inv_issuer_address");
        assert!(a.starts_with('\u{e9}') && a.ends_with(&"9".repeat(16)));
        // Kode pos kosong atau hanya spasi tidak meninggalkan spasi di ujung.
        let tanpa_pos = IssuerSource {
            postal_code: Some("   ".into()),
            ..s
        };
        assert_eq!(tanpa_pos.address().chars().count(), 704);
        assert!(!tanpa_pos.address().ends_with(' '));
    }
}
