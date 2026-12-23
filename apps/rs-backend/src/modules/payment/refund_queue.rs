//! Antrean Keuangan dana pasien yang perlu dikembalikan secara manual (TD-1205; TD-749(c) bagian manual; T1 ADR-015).
//!
//! Sampai mesin refund (US-806/US-808, DD A14) dibangun, dana pasien yang masuk tetapi tidak menjadi pembayaran
//! pesanan diselesaikan manual oleh Keuangan (`[USER] KEPUTUSAN-2029`). Antrean ini menampilkan setiap penerimaan dana
//! `payment_receipt` selain `captured` menurut penilaian KEPUTUSAN-695:
//!
//! - `duplicate` = RF-12 (pembayaran ganda, US-802 AC6);
//! - `late_unavailable` = RF-13 (dana sesudah pesanan kedaluwarsa tanpa slot/stok, US-802 AC5);
//! - `amount_mismatch` = RF-14 (nominal berbeda, US-802 AC3; pemeriksaan Keuangan PB-16).
//!
//! Nominal yang dikembalikan untuk ketiga kasus = seluruh dana yang diterima (PRD §3.5 matriks refund, kelompok penyebab
//! platform). Hanya membaca: tidak ada penandaan "sudah dikembalikan" di sistem (pencatatan refund menunggu DD A14 dan
//! keputusan pemilik), sehingga bukan aksi sensitif dan tanpa event audit. Isi tanpa data pasien atau penerima layanan:
//! referensi pembayaran untuk dasbor payment gateway, nomor pesanan, rekanan, nominal, metode, dan waktu.

use super::error::RefundQueueError as E;
use super::refund_queue_repo::{self as repo, QueueRow};
use crate::modules::ordering::api::{self as ordering, FinanceOrderRef, OrderingError};
use authz::{AdminSubRole, Principal};
use envelope::FieldError;
use foundation::Uuid;
use observability::security::{self, AccessDenial};
use sqlx::PgPool;
use time::OffsetDateTime;

/// Pola rute untuk security log.
pub(super) const ROUTE: &str = "/backoffice/v1/patient-refund-queue";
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

fn gate(principal: &Principal) -> Result<(), E> {
    if principal.has_sub_role(AdminSubRole::Finance) {
        Ok(())
    } else {
        security::access_denied(
            Some(principal.account_id()),
            ROUTE,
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
    gate(principal)?;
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
    }
}
