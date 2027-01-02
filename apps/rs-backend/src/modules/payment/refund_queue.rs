//! Antrean Keuangan dana pasien yang masuk tetapi tidak menjadi pembayaran pesanan (TD-1205; US-806, US-802 AC3/AC5/AC6;
//! T1 ADR-015). Menampilkan setiap penerimaan dana `payment_receipt` selain `captured` menurut penilaian KEPUTUSAN-695:
//!
//! - `duplicate` = RF-12 (pembayaran ganda, US-802 AC6): refund dibuat otomatis saat dana dicatat;
//! - `late_unavailable` = RF-13 (dana sesudah pesanan kedaluwarsa tanpa slot/stok, US-802 AC5): refund otomatis;
//! - `amount_mismatch` = RF-14 (nominal berbeda, US-802 AC3): Keuangan memeriksa dan membuat refund dalam PB-16
//!   ([`create_refund`]); bila PB-16 habis tanpa tindakan, pekerja refund membuatnya otomatis
//!   (`refund_unconfirmed::refund_overdue_amount_mismatch`).
//!
//! Nominal yang dikembalikan untuk ketiga kasus = seluruh dana yang diterima (PRD §3.5, kelompok penyebab platform).
//! Setiap baris menyebut refund-nya bila sudah ada. [`create_refund`] juga melayani RF-12/RF-13 atas dana yang
//! tercatat sebelum pembuatan otomatis ada; kasus diturunkan dari hasil penilaian dana, bukan dari klien. Membuat refund
//! adalah aksi sensitif (E-08 di transaksinya); membaca antrean tidak diaudit. Isi tanpa data pasien atau penerima
//! layanan: referensi pembayaran untuk dasbor payment gateway, nomor pesanan, rekanan, nominal, metode, dan waktu.

use super::error::RefundQueueError as E;
use super::refund::RefundError;
use super::refund_domain::RefundStatus;
use super::refund_queue_repo::{self as repo, QueueRow};
use super::refund_unconfirmed::{self as unconfirmed, ReceiptRefund};
use crate::modules::ordering::api::{self as ordering, FinanceOrderRef, OrderingError};
use audit::{Actor, AuditContext, AuditedTxError, Code, Source, SourceComponent, in_audited_tx};
use authz::{AdminSubRole, Principal};
use envelope::FieldError;
use foundation::{Clock, Uuid};
use observability::security::{self, AccessDenial};
use sqlx::PgPool;
use time::OffsetDateTime;

/// Pola rute untuk security log.
pub(super) const ROUTE: &str = "/backoffice/v1/patient-refund-queue";
/// Pola rute pembuatan refund untuk security log (bukan URL berisi ID).
pub(super) const ROUTE_REFUND: &str =
    "/backoffice/v1/patient-refund-queue/{payment_receipt_id}/refund";
/// Ukuran halaman bawaan.
pub(super) const DEFAULT_PAGE: i64 = 20;
/// Ukuran halaman terbesar.
pub(super) const MAX_PAGE: i64 = 100;

/// Kasus refund dana yang tidak menjadi pembayaran pesanan (PRD §3.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RefundCase {
    /// RF-12: pembayaran ganda.
    Rf12,
    /// RF-13: dana sesudah pesanan kedaluwarsa, slot/stok tidak tersedia.
    Rf13,
    /// RF-14: nominal berbeda dari total pesanan.
    Rf14,
}

impl RefundCase {
    pub(super) const ALL: [Self; 3] = [Self::Rf12, Self::Rf13, Self::Rf14];

    /// Kode kasus di API (`rf_12`, sama dengan DD A14.1 `refund_case`).
    pub(super) const fn code(self) -> &'static str {
        match self {
            Self::Rf12 => "rf_12",
            Self::Rf13 => "rf_13",
            Self::Rf14 => "rf_14",
        }
    }

    /// Hasil penilaian penerimaan (`payment_receipt.outcome`) untuk kasus ini.
    pub(super) const fn outcome(self) -> &'static str {
        match self {
            Self::Rf12 => "duplicate",
            Self::Rf13 => "late_unavailable",
            Self::Rf14 => "amount_mismatch",
        }
    }

    /// Kasus dari hasil penilaian; `captured` dan nilai lain = `None`.
    pub(super) fn from_outcome(outcome: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.outcome() == outcome)
    }

    /// Kasus dari kode API.
    pub(super) fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.code() == code)
    }
}

/// Posisi halaman: `(created_at, id)` baris terakhir.
pub(super) type Position = (OffsetDateTime, Uuid);

/// Satu dana yang perlu dikembalikan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct QueueItem {
    pub(super) payment_receipt_id: Uuid,
    pub(super) refund_case: RefundCase,
    pub(super) recorded_at: OffsetDateTime,
    pub(super) received_at: OffsetDateTime,
    pub(super) amount_received_idr: i64,
    pub(super) expected_amount_idr: i64,
    pub(super) gateway_provider: String,
    pub(super) gateway_order_ref: String,
    pub(super) gateway_transaction_ref: Option<String>,
    pub(super) payment_method_code: String,
    pub(super) order: FinanceOrderRef,
    /// Refund atas dana ini bila sudah dibuat: ID dan status kini.
    pub(super) refund: Option<(Uuid, RefundStatus)>,
}

/// Satu halaman antrean.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct QueuePage {
    pub(super) items: Vec<QueueItem>,
    pub(super) next: Option<Position>,
}

fn invalid(field: &str, message: &str) -> E {
    E::Validation(vec![FieldError::new(field, "invalid_format", message)])
}

/// Cursor halaman berikutnya: `<mikrodetik unix>.<uuid>`.
pub(super) fn cursor(p: Position) -> String {
    format!("{}.{}", p.0.unix_timestamp_nanos() / 1000, p.1.hyphenated())
}

/// Membaca cursor; bentuk lain `422` pada `cursor`.
pub(super) fn parse_cursor(raw: &str) -> Result<Position, E> {
    let bad = || invalid("cursor", "Cursor tidak valid");
    let (micros, id) = raw.split_once('.').ok_or_else(bad)?;
    let micros: i128 = micros.parse().map_err(|_| bad())?;
    let nanos = micros.checked_mul(1000).ok_or_else(bad)?;
    let at = OffsetDateTime::from_unix_timestamp_nanos(nanos).map_err(|_| bad())?;
    let id = Uuid::parse_str(id).map_err(|_| bad())?;
    Ok((at, id))
}

/// Ukuran halaman: kosong = [`DEFAULT_PAGE`]; di luar 1..=[`MAX_PAGE`] = `422` pada `limit`.
pub(super) fn page_size(limit: Option<i64>) -> Result<i64, E> {
    match limit {
        None => Ok(DEFAULT_PAGE),
        Some(n) if (1..=MAX_PAGE).contains(&n) => Ok(n),
        Some(_) => Err(invalid("limit", "Jumlah item 1 sampai 100")),
    }
}

/// Filter kasus: kosong = semua; kode lain = `422` pada `refund_case`.
pub(super) fn case_filter(raw: Option<&str>) -> Result<Option<RefundCase>, E> {
    match raw {
        None => Ok(None),
        Some(c) => RefundCase::from_code(c)
            .map(Some)
            .ok_or_else(|| invalid("refund_case", "Kasus harus rf_12, rf_13, atau rf_14")),
    }
}

fn gate(principal: &Principal, route: &'static str) -> Result<(), E> {
    if principal.has_sub_role(AdminSubRole::Finance) {
        Ok(())
    } else {
        security::access_denied(
            Some(principal.account_id()),
            route,
            AccessDenial::RoleNotAllowed,
        );
        Err(E::Forbidden)
    }
}

fn ordering_err(e: OrderingError) -> E {
    match e {
        OrderingError::Database => E::Database,
        _ => E::Internal("ordering"),
    }
}

/// Menggabungkan baris penerimaan dengan rujukan pesanannya. Penerimaan `captured` atau bernilai di luar CHECK, dan
/// pesanan yang tidak ditemukan, = data tidak konsisten (500): antrean uang tidak boleh diam-diam melewatkan baris.
fn assemble(rows: Vec<QueueRow>, orders: &[FinanceOrderRef]) -> Result<Vec<QueueItem>, E> {
    rows.into_iter()
        .map(|r| {
            let refund_case =
                RefundCase::from_outcome(&r.outcome).ok_or(E::Internal("receipt_outcome"))?;
            let order = orders
                .iter()
                .find(|o| o.order_id == r.patient_order_id)
                .cloned()
                .ok_or(E::Internal("order_missing"))?;
            let refund = match (r.refund_id, r.refund_status.as_deref()) {
                (None, None) => None,
                (Some(id), Some(status)) => Some((
                    id,
                    RefundStatus::parse(status).ok_or(E::Internal("refund_status"))?,
                )),
                // Refund tanpa proyeksi status = data tidak konsisten.
                _ => return Err(E::Internal("refund_state_missing")),
            };
            Ok(QueueItem {
                payment_receipt_id: r.id,
                refund_case,
                recorded_at: r.created_at,
                received_at: r.received_at,
                amount_received_idr: r.amount_received_idr,
                expected_amount_idr: r.attempt_amount_idr,
                gateway_provider: r.gateway_provider,
                gateway_order_ref: r.gateway_order_ref,
                gateway_transaction_ref: r.gateway_transaction_ref,
                payment_method_code: r.payment_method_code,
                order,
                refund,
            })
        })
        .collect()
}

/// Satu halaman antrean, terbaru dulu (hanya Keuangan; sub-peran lain `403` tercatat di security log).
pub(super) async fn queue(
    pool: &PgPool,
    principal: &Principal,
    case: Option<RefundCase>,
    after: Option<Position>,
    limit: i64,
) -> Result<QueuePage, E> {
    gate(principal, ROUTE)?;
    let mut conn = pool.acquire().await?;
    let mut rows = repo::page(&mut conn, case.map(RefundCase::outcome), after, limit + 1).await?;
    drop(conn);
    let more = i64::try_from(rows.len()).map_err(|_| E::Internal("page_len"))? > limit;
    if more {
        rows.truncate(usize::try_from(limit).map_err(|_| E::Internal("page_len"))?);
    }
    let next = if more {
        rows.last().map(|r| (r.created_at, r.id))
    } else {
        None
    };
    let mut ids: Vec<Uuid> = rows.iter().map(|r| r.patient_order_id).collect();
    ids.sort_unstable();
    ids.dedup();
    let orders = ordering::finance_order_refs(pool, &ids)
        .await
        .map_err(ordering_err)?;
    Ok(QueuePage {
        items: assemble(rows, &orders)?,
        next,
    })
}

/// Refund atas satu penerimaan dana (hasil [`create_refund`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ReceiptRefundOutcome {
    pub(super) refund_id: Uuid,
    pub(super) refund_case: RefundCase,
    pub(super) status: RefundStatus,
    pub(super) amount_idr: i64,
    pub(super) status_changed_at: OffsetDateTime,
    /// `true` = refund sudah ada sebelum permintaan ini (dibuat otomatis, oleh Keuangan lain, atau kiriman ulang);
    /// tanpa efek.
    pub(super) replayed: bool,
}

fn actor(principal: &Principal) -> Result<Actor, E> {
    let code = |v: &str| Code::new(v).map_err(|_| E::Internal("actor"));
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

fn context(principal: &Principal) -> Result<AuditContext, E> {
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!("client_ip_missing");
        E::Internal("client_ip_missing")
    })?;
    Ok(AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    ))
}

fn refund_err(e: RefundError) -> E {
    match e {
        RefundError::Database => E::Database,
        RefundError::AlreadyRefunded | RefundError::NoCapturedFunds => {
            E::Internal("receipt_refund")
        }
        RefundError::Internal(what) => E::Internal(what),
    }
}

/// Keuangan membuat refund seluruh dana atas penerimaan `receipt_id` (RF-14 dalam PB-16, US-802 AC3; juga RF-12/RF-13
/// yang belum punya refund). Refund lahir "Diproses" oleh Keuangan, E-08, pasien diberi tahu "refund dibuat", dan
/// pekerja refund mengeksekusinya seperti refund lain. Penerimaan tidak ada atau `captured` = `404`. Penerimaan yang
/// sudah punya refund = jawaban refund itu dengan `replayed` tanpa efek (idempoten; permintaan bersamaan menghasilkan
/// satu refund karena pesanan dikunci lebih dulu).
pub(super) async fn create_refund(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    receipt_id: Uuid,
) -> Result<ReceiptRefundOutcome, E> {
    gate(principal, ROUTE_REFUND)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let finance = principal.account_id();
    let correlation_id = principal.correlation_id();
    let before = unconfirmed::unconfirmed_receipt(pool, receipt_id)
        .await
        .map_err(refund_err)?
        .ok_or(E::NotFound)?;
    let mut created = false;
    if before.refund_id.is_none() {
        let order_id = before.patient_order_id;
        let now = clock.now();
        let result = in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                let partner_id = unconfirmed::lock_order_partner(&mut *conn, order_id)
                    .await?
                    .ok_or(RefundError::Internal("order_missing"))?;
                match unconfirmed::refund_receipt_in_tx(
                    &mut *conn,
                    receipt_id,
                    partner_id,
                    Some(finance),
                    tx_actor,
                    correlation_id,
                    &ctx,
                    now,
                )
                .await?
                {
                    ReceiptRefund::Created(c) => Ok(((), c.events)),
                    ReceiptRefund::Exists => Err(RefundError::AlreadyRefunded),
                }
            })
        })
        .await;
        match result {
            Ok(()) => created = true,
            Err(AuditedTxError::Work(RefundError::AlreadyRefunded)) => {}
            Err(AuditedTxError::Work(e)) => return Err(refund_err(e)),
            Err(AuditedTxError::Audit(_)) => return Err(E::Internal("audit")),
            Err(AuditedTxError::Database { .. }) => return Err(E::Database),
        }
    }
    let after = unconfirmed::unconfirmed_receipt(pool, receipt_id)
        .await
        .map_err(refund_err)?
        .ok_or(E::Internal("receipt_missing"))?;
    let refund_case =
        RefundCase::from_outcome(&after.outcome).ok_or(E::Internal("receipt_outcome"))?;
    let (Some(refund_id), Some(status), Some(status_changed_at)) = (
        after.refund_id,
        after.refund_status.as_deref(),
        after.refund_updated_at,
    ) else {
        return Err(E::Internal("refund_missing"));
    };
    Ok(ReceiptRefundOutcome {
        refund_id,
        refund_case,
        status: RefundStatus::parse(status).ok_or(E::Internal("refund_status"))?,
        amount_idr: after.amount_received_idr,
        status_changed_at,
        replayed: !created,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundation::new_id;

    fn codes(e: E) -> Vec<(String, String)> {
        match e {
            E::Validation(v) => v.into_iter().map(|f| (f.field, f.code)).collect(),
            other => panic!("bukan validasi: {other}"),
        }
    }

    // trace: TD-1205 (RF-12/RF-13/RF-14 dari penilaian KEPUTUSAN-695; captured bukan antrean)
    #[test]
    fn cases_follow_receipt_outcomes() {
        assert_eq!(
            RefundCase::from_outcome("duplicate"),
            Some(RefundCase::Rf12)
        );
        assert_eq!(
            RefundCase::from_outcome("late_unavailable"),
            Some(RefundCase::Rf13)
        );
        assert_eq!(
            RefundCase::from_outcome("amount_mismatch"),
            Some(RefundCase::Rf14)
        );
        for other in ["captured", "", "DUPLICATE", "refunded"] {
            assert_eq!(RefundCase::from_outcome(other), None, "{other}");
        }
        for c in RefundCase::ALL {
            assert_eq!(RefundCase::from_code(c.code()), Some(c));
        }
    }

    // trace: TD-1205 (filter kasus dan ukuran halaman ditolak 422, bukan ditebak)
    #[test]
    fn filter_and_page_size_reject_unknown_values() {
        assert_eq!(case_filter(None).unwrap(), None);
        assert_eq!(case_filter(Some("rf_14")).unwrap(), Some(RefundCase::Rf14));
        for bad in ["", "rf_01", "RF_12", "amount_mismatch", "rf_12 "] {
            assert_eq!(
                codes(case_filter(Some(bad)).unwrap_err()),
                [("refund_case".into(), "invalid_format".into())],
                "{bad}"
            );
        }
        assert_eq!(page_size(None).unwrap(), DEFAULT_PAGE);
        assert_eq!(page_size(Some(1)).unwrap(), 1);
        assert_eq!(page_size(Some(MAX_PAGE)).unwrap(), MAX_PAGE);
        for n in [0, -1, MAX_PAGE + 1, i64::MAX] {
            assert_eq!(
                codes(page_size(Some(n)).unwrap_err()),
                [("limit".into(), "invalid_format".into())],
                "{n}"
            );
        }
    }

    #[test]
    fn cursor_round_trips_and_rejects_garbage() {
        let p = (
            time::macros::datetime!(2027-03-01 01:02:03.456789 UTC),
            new_id(),
        );
        assert_eq!(parse_cursor(&cursor(p)).unwrap(), p);
        let nil = "00000000-0000-0000-0000-000000000000";
        for bad in [
            String::new(),
            "x".to_string(),
            "1.x".to_string(),
            format!("x.{nil}"),
            "1.2.3".to_string(),
            format!("{}.{nil}", "9".repeat(40)),
        ] {
            assert_eq!(
                codes(parse_cursor(&bad).unwrap_err()),
                [("cursor".into(), "invalid_format".into())],
                "{bad}"
            );
        }
    }

    fn row(outcome: &str, order: Uuid) -> QueueRow {
        QueueRow {
            id: new_id(),
            created_at: time::macros::datetime!(2027-03-01 01:00 UTC),
            patient_order_id: order,
            gateway_transaction_ref: None,
            amount_received_idr: 1,
            received_at: time::macros::datetime!(2027-03-01 01:00 UTC),
            outcome: outcome.to_string(),
            gateway_provider: "doku_simulation".into(),
            gateway_order_ref: "PP-270301-ABCDEF".into(),
            payment_method_code: "QRIS".into(),
            attempt_amount_idr: 2,
            refund_id: None,
            refund_status: None,
        }
    }

    fn order_ref(id: Uuid) -> FinanceOrderRef {
        FinanceOrderRef {
            order_id: id,
            order_number: "RS-270301-ABCDEF".into(),
            order_kind: "clinic_registration".into(),
            status: "expired".into(),
            partner_name: "Klinik Sintetis".into(),
        }
    }

    // trace: TD-1205 (antrean uang tidak melewatkan baris diam-diam: data tidak konsisten = 500)
    #[test]
    fn inconsistent_rows_fail_closed() {
        let order = new_id();
        let ok = assemble(vec![row("amount_mismatch", order)], &[order_ref(order)]).unwrap();
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].refund_case, RefundCase::Rf14);
        assert_eq!(ok[0].expected_amount_idr, 2);
        assert!(matches!(
            assemble(vec![row("captured", order)], &[order_ref(order)]),
            Err(E::Internal("receipt_outcome"))
        ));
        assert!(matches!(
            assemble(vec![row("duplicate", order)], &[order_ref(new_id())]),
            Err(E::Internal("order_missing"))
        ));
        // Refund yang sudah ada tampil bersama statusnya; refund tanpa proyeksi atau status asing = 500.
        let refund = new_id();
        let done = QueueRow {
            refund_id: Some(refund),
            refund_status: Some("processing".into()),
            ..row("duplicate", order)
        };
        let ok = assemble(vec![done.clone()], &[order_ref(order)]).unwrap();
        assert_eq!(ok[0].refund, Some((refund, RefundStatus::Processing)));
        for (id, status) in [
            (Some(refund), None),
            (None, Some("processing")),
            (Some(refund), Some("refunded")),
        ] {
            let bad = QueueRow {
                refund_id: id,
                refund_status: status.map(str::to_owned),
                ..done.clone()
            };
            assert!(assemble(vec![bad], &[order_ref(order)]).is_err());
        }
    }
}
