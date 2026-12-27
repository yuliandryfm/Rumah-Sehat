//! Laporan transaksi pasien untuk Keuangan (US-811 AC1 dan AC3 bagian pasien; T1 ADR-015). Hanya membaca, kecuali
//! event ekspor E-12.
//!
//! Satu transaksi = satu pesanan pasien yang dikonfirmasi oleh tangkapan dana (`payment_capture`, satu per pesanan).
//! Pesanan dan rekanan dibaca lewat `ordering::api`; percobaan yang dibayar dari tangkapan menentukan harga terkunci yang
//! tepat (satu pesanan dapat punya beberapa percobaan). Setiap angka berasal dari harga terkunci saat pembayaran
//! (komponen harga, biaya transaksi, MDR QRIS terkunci), BUKAN laporan penyedia: pajak (CR-013, menunggu PT-28), refund
//! (menunggu mesin refund US-806/US-808), dan status pembagian dari payment gateway (menunggu US-803 AC2 dan PT-36)
//! belum punya sumber, jadi tidak ditampilkan. Periode dalam WIB (AB-42): `from` dan `to` adalah tanggal WIB termasuk.
//!
//! Ringkasan dan ekspor membaca seluruh hasil filter (paling banyak [`EXPORT_MAX_ROWS`]; lebih = `422`, berkas atau
//! angka tidak pernah dipotong diam-diam). Ekspor mencatat E-12 (siapa, kapan, filter, jumlah baris; tanpa isi baris)
//! dan baru sesudah event ter-commit berkas dikirim; event gagal ditulis = tidak ada berkas. Sel CSV melewati
//! `csv_safe` (penetralan formula, SRC-407). Tanpa data pasien atau penerima layanan.

use super::error::TransactionReportError as E;
use super::transaction_report_repo::{self as repo, CaptureRow};
use crate::modules::ordering::api::{
    self as ordering, LockAmounts, ORDER_KINDS, OrderingError, PAID_ORDER_STATUSES, PaidOrder,
    PaidOrderFilter,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectId, ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::{AdminSubRole, Principal};
use csv_safe::{cell, line};
use envelope::FieldError;
use foundation::{Clock, Uuid};
use observability::security::{self, AccessDenial};
use sqlx::PgPool;
use std::convert::Infallible;
use time::macros::{format_description, offset};
use time::{Date, OffsetDateTime};

/// Pola rute untuk security log.
pub(super) const ROUTE: &str = "/backoffice/v1/patient-transactions";
/// Rute ringkasan.
pub(super) const ROUTE_SUMMARY: &str = "/backoffice/v1/patient-transactions/summary";
/// Rute ekspor.
pub(super) const ROUTE_EXPORT: &str = "/backoffice/v1/patient-transactions/export";
/// Ukuran halaman bawaan.
pub(super) const DEFAULT_PAGE: i64 = 20;
/// Ukuran halaman terbesar.
pub(super) const MAX_PAGE: i64 = 100;
/// Selisih terbesar antara tanggal awal dan akhir: 365 hari = 366 hari kalender termasuk kedua ujung.
pub(super) const MAX_RANGE_DAYS: i64 = 365;
/// Baris terbanyak untuk ringkasan dan ekspor.
pub(super) const EXPORT_MAX_ROWS: usize = 5_000;
/// Baris per halaman saat membaca seluruh hasil.
const SCAN_PAGE: i64 = 250;

/// Jenis objek event ekspor.
const EXPORT_OBJECT_TYPE: &str = "patient_transaction_export";
/// ID objek event ekspor (kode tertutup).
const EXPORT_OBJECT_ID: &str = "patient_transactions_csv";
/// Nama aksi E-12.
const EXPORT_ACTION: &str = "patient_transactions_exported";

/// Daftar izin before/after event ekspor (ADR-009 butir 7): filter bertipe dan jumlah baris.
static EXPORT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    EXPORT_OBJECT_TYPE,
    &[
        FieldRule::value("period_from"),
        FieldRule::value("period_to"),
        FieldRule::value("partner_id"),
        FieldRule::value("order_kind"),
        FieldRule::value("status"),
        FieldRule::value("row_count"),
    ],
);

/// Filter mentah dari kueri.
#[derive(Debug, Default, Clone)]
pub(super) struct RawFilter {
    pub(super) from: Option<String>,
    pub(super) to: Option<String>,
    pub(super) partner_id: Option<String>,
    pub(super) order_kind: Option<String>,
    pub(super) status: Option<String>,
}

/// Posisi halaman: `(waktu konfirmasi, ID event)` baris terakhir.
pub(super) type Position = (OffsetDateTime, Uuid);

/// Satu transaksi pasien.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Transaction {
    pub(super) paid_at: OffsetDateTime,
    pub(super) order: PaidOrder,
    pub(super) payment_method_code: String,
    pub(super) gateway_provider: String,
    pub(super) amounts: LockAmounts,
}

/// Satu halaman transaksi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TransactionPage {
    pub(super) items: Vec<Transaction>,
    pub(super) next: Option<Position>,
}

/// Jumlah per komponen atas seluruh hasil filter (Rupiah).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Summary {
    pub(super) transaction_count: i64,
    pub(super) total_idr: i64,
    pub(super) partner_price_idr: i64,
    pub(super) margin_idr: i64,
    pub(super) shipping_fee_idr: i64,
    pub(super) transaction_fee_idr: i64,
    pub(super) mdr_idr: i64,
    pub(super) partner_share_idr: i64,
}

/// Isi CSV siap kirim.
pub(super) struct CsvFile {
    pub(super) filename: String,
    pub(super) body: String,
    pub(super) rows: i64,
}

fn invalid(field: &str, code: &str, message: &str) -> E {
    E::Validation(vec![FieldError::new(field, code, message)])
}

fn parse_date(errors: &mut Vec<FieldError>, name: &str, raw: Option<&str>) -> Option<Date> {
    let raw = raw?;
    match Date::parse(raw, format_description!("[year]-[month]-[day]")) {
        Ok(d) => Some(d),
        Err(_) => {
            errors.push(FieldError::new(
                name,
                "invalid_format",
                "Tanggal harus berformat YYYY-MM-DD",
            ));
            None
        }
    }
}

/// Mengurai dan memvalidasi filter. Periode dalam tanggal WIB termasuk kedua ujung; `to` kurang dari `from`, atau
/// rentang lebih dari [`MAX_RANGE_DAYS`] hari, ditolak. Jenis dan status di luar daftar tertutup ditolak (`422`).
pub(super) fn parse_filter(raw: &RawFilter) -> Result<PaidOrderFilter, E> {
    let mut errors = Vec::new();
    let from = parse_date(&mut errors, "from", raw.from.as_deref());
    let to = parse_date(&mut errors, "to", raw.to.as_deref());
    if let (Some(f), Some(t)) = (from, to) {
        if t < f {
            errors.push(FieldError::new(
                "to",
                "out_of_range",
                "Tanggal akhir tidak boleh sebelum tanggal awal",
            ));
        } else if (t - f).whole_days() > MAX_RANGE_DAYS {
            errors.push(FieldError::new(
                "to",
                "out_of_range",
                "Rentang periode paling panjang 366 hari",
            ));
        }
    }
    let partner_id = match raw.partner_id.as_deref() {
        None => None,
        Some(p) => match Uuid::parse_str(p) {
            Ok(id) => Some(id),
            Err(_) => {
                errors.push(FieldError::new(
                    "partner_id",
                    "invalid_format",
                    "ID rekanan tidak valid",
                ));
                None
            }
        },
    };
    let order_kind = closed_set(
        &mut errors,
        "order_kind",
        raw.order_kind.as_deref(),
        &ORDER_KINDS,
        "Jenis pesanan tidak dikenal",
    );
    let status = closed_set(
        &mut errors,
        "status",
        raw.status.as_deref(),
        &PAID_ORDER_STATUSES,
        "Status pesanan tidak dikenal",
    );
    if !errors.is_empty() {
        return Err(E::Validation(errors));
    }
    let wib = offset!(+7);
    Ok(PaidOrderFilter {
        from: from.map(|d| d.midnight().assume_offset(wib)),
        to: match to {
            None => None,
            Some(d) => Some(
                d.next_day()
                    .ok_or_else(|| invalid("to", "out_of_range", "Tanggal akhir di luar rentang"))?
                    .midnight()
                    .assume_offset(wib),
            ),
        },
        partner_id,
        order_kind,
        status,
    })
}

fn closed_set(
    errors: &mut Vec<FieldError>,
    name: &str,
    raw: Option<&str>,
    allowed: &[&str],
    message: &str,
) -> Option<String> {
    let v = raw?;
    if allowed.contains(&v) {
        Some(v.to_string())
    } else {
        errors.push(FieldError::new(name, "invalid_format", message));
        None
    }
}

/// Cursor halaman berikutnya: `<mikrodetik unix>.<uuid>`.
pub(super) fn cursor(p: Position) -> String {
    format!("{}.{}", p.0.unix_timestamp_nanos() / 1000, p.1.hyphenated())
}

/// Membaca cursor; bentuk lain `422` pada `cursor`.
pub(super) fn parse_cursor(raw: &str) -> Result<Position, E> {
    let bad = || invalid("cursor", "invalid_format", "Cursor tidak valid");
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
        Some(_) => Err(invalid(
            "limit",
            "invalid_format",
            "Jumlah item 1 sampai 100",
        )),
    }
}

/// Kebijakan peran ekspor (hanya Keuangan), dipanggil handler SEBELUM batas ekspor TD-1622 supaya akun non-Keuangan
/// selalu `403` dan tidak pernah menghabiskan anggaran per akun maupun global milik Keuangan (review p21).
pub(super) fn authorize_export(principal: &Principal) -> Result<(), E> {
    gate(principal, ROUTE_EXPORT, &[AdminSubRole::Finance])
}

fn gate(principal: &Principal, route: &'static str, allowed: &[AdminSubRole]) -> Result<(), E> {
    if allowed.iter().any(|r| principal.has_sub_role(*r)) {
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

/// Menggabungkan pesanan terbayar dengan tangkapan dan harga terkunci percobaan yang dibayar. Pesanan tanpa tangkapan,
/// harga terkunci yang hilang atau milik pesanan lain, dan nominal tangkapan berbeda dari total terkunci = data tidak
/// konsisten (500): laporan uang tidak boleh diam-diam melewatkan atau mengarang baris.
fn assemble(
    orders: Vec<PaidOrder>,
    captures: &[CaptureRow],
    locks: &[LockAmounts],
) -> Result<Vec<Transaction>, E> {
    orders
        .into_iter()
        .map(|o| {
            let capture = captures
                .iter()
                .find(|c| c.patient_order_id == o.order_id)
                .ok_or(E::Internal("capture_missing"))?;
            let lock = locks
                .iter()
                .find(|l| l.lock_id == capture.order_price_lock_id)
                .ok_or(E::Internal("price_lock_missing"))?;
            if lock.order_id != o.order_id || lock.total_idr != capture.amount_idr {
                return Err(E::Internal("amount_inconsistent"));
            }
            Ok(Transaction {
                paid_at: o.paid_at,
                payment_method_code: capture.payment_method_code.clone(),
                gateway_provider: capture.gateway_provider.clone(),
                amounts: *lock,
                order: o,
            })
        })
        .collect()
}

async fn load_page(
    pool: &PgPool,
    filter: &PaidOrderFilter,
    after: Option<Position>,
    limit: i64,
) -> Result<TransactionPage, E> {
    let mut orders = ordering::paid_orders_page(pool, filter, after, limit + 1)
        .await
        .map_err(ordering_err)?;
    let want = usize::try_from(limit).map_err(|_| E::Internal("page_len"))?;
    let more = orders.len() > want;
    if more {
        orders.truncate(want);
    }
    let next = if more {
        orders.last().map(|o| (o.paid_at, o.event_id))
    } else {
        None
    };
    let ids: Vec<Uuid> = orders.iter().map(|o| o.order_id).collect();
    let captures = if ids.is_empty() {
        Vec::new()
    } else {
        repo::captures(pool, &ids).await?
    };
    let mut lock_ids: Vec<Uuid> = captures.iter().map(|c| c.order_price_lock_id).collect();
    lock_ids.sort_unstable();
    lock_ids.dedup();
    let locks = ordering::price_lock_amounts(pool, &lock_ids)
        .await
        .map_err(ordering_err)?;
    Ok(TransactionPage {
        items: assemble(orders, &captures, &locks)?,
        next,
    })
}

/// Satu halaman transaksi, terbaru dulu (Keuangan dan Super Admin; sub-peran lain `403` tercatat di security log).
pub(super) async fn page(
    pool: &PgPool,
    principal: &Principal,
    filter: &PaidOrderFilter,
    after: Option<Position>,
    limit: i64,
) -> Result<TransactionPage, E> {
    gate(
        principal,
        ROUTE,
        &[AdminSubRole::Finance, AdminSubRole::SuperAdmin],
    )?;
    load_page(pool, filter, after, limit).await
}

fn too_many() -> E {
    E::Validation(vec![FieldError::new(
        "$query",
        "out_of_range",
        format!("Hasil melebihi {EXPORT_MAX_ROWS} transaksi; persempit filter"),
    )])
}

/// Seluruh transaksi hasil filter (paling banyak [`EXPORT_MAX_ROWS`]; lebih = `422`).
async fn collect_all(pool: &PgPool, filter: &PaidOrderFilter) -> Result<Vec<Transaction>, E> {
    let mut all: Vec<Transaction> = Vec::new();
    let mut after = None;
    loop {
        let p = load_page(pool, filter, after, SCAN_PAGE).await?;
        all.extend(p.items);
        if all.len() > EXPORT_MAX_ROWS {
            return Err(too_many());
        }
        match p.next {
            Some(n) => after = Some(n),
            None => return Ok(all),
        }
    }
}

fn add(total: i64, v: i64) -> Result<i64, E> {
    total.checked_add(v).ok_or(E::Internal("sum_overflow"))
}

fn summarize(rows: &[Transaction]) -> Result<Summary, E> {
    let mut s = Summary::default();
    for r in rows {
        let a = &r.amounts;
        s.transaction_count = add(s.transaction_count, 1)?;
        s.total_idr = add(s.total_idr, a.total_idr)?;
        s.partner_price_idr = add(s.partner_price_idr, a.partner_price_idr)?;
        s.margin_idr = add(s.margin_idr, a.margin_idr)?;
        s.shipping_fee_idr = add(s.shipping_fee_idr, a.shipping_fee_idr)?;
        s.transaction_fee_idr = add(s.transaction_fee_idr, a.transaction_fee_idr)?;
        s.mdr_idr = add(s.mdr_idr, a.mdr_idr.unwrap_or(0))?;
        s.partner_share_idr = add(s.partner_share_idr, a.partner_share_idr)?;
    }
    Ok(s)
}

/// Ringkasan seluruh hasil filter (Keuangan dan Super Admin).
pub(super) async fn summary(
    pool: &PgPool,
    principal: &Principal,
    filter: &PaidOrderFilter,
) -> Result<Summary, E> {
    gate(
        principal,
        ROUTE_SUMMARY,
        &[AdminSubRole::Finance, AdminSubRole::SuperAdmin],
    )?;
    summarize(&collect_all(pool, filter).await?)
}

/// Kolom berkas, urut.
pub(super) const HEADER: [&str; 14] = [
    "nomor_pesanan",
    "jenis_pesanan",
    "rekanan",
    "status_pesanan",
    "waktu_bayar_wib",
    "metode_pembayaran",
    "penyedia_pembayaran",
    "harga_rekanan_idr",
    "margin_idr",
    "ongkos_kirim_idr",
    "biaya_transaksi_idr",
    "mdr_qris_idr",
    "bagian_rekanan_idr",
    "total_dibayar_idr",
];

/// Waktu `t` dalam WIB, `YYYY-MM-DD HH:MM:SS` (AB-42).
pub(super) fn wib_text(t: OffsetDateTime) -> Result<String, E> {
    t.to_offset(offset!(+7))
        .format(format_description!(
            "[year]-[month]-[day] [hour]:[minute]:[second]"
        ))
        .map_err(|_| E::Internal("timestamp_format"))
}

/// Isi CSV: BOM UTF-8 (Excel), judul kolom, satu baris per transaksi (urutan masukan). Setiap sel melewati
/// `csv_safe::cell`; angka murni digit.
pub(super) fn render_csv(rows: &[Transaction]) -> Result<String, E> {
    let mut out = String::from("\u{FEFF}");
    out.push_str(&line(&HEADER.map(cell)));
    for r in rows {
        let a = &r.amounts;
        out.push_str(&line(&[
            cell(&r.order.order_number),
            cell(&r.order.order_kind),
            cell(&r.order.partner_name),
            cell(&r.order.status),
            cell(&wib_text(r.paid_at)?),
            cell(&r.payment_method_code),
            cell(&r.gateway_provider),
            cell(&a.partner_price_idr.to_string()),
            cell(&a.margin_idr.to_string()),
            cell(&a.shipping_fee_idr.to_string()),
            cell(&a.transaction_fee_idr.to_string()),
            cell(&a.mdr_idr.map(|v| v.to_string()).unwrap_or_default()),
            cell(&a.partner_share_idr.to_string()),
            cell(&a.total_idr.to_string()),
        ]));
    }
    Ok(out)
}

fn actor(p: &Principal) -> Result<Actor, E> {
    let code = |v: &str| Code::new(v).map_err(|_| E::Internal("export_actor"));
    let roles = p
        .sub_roles()
        .iter()
        .map(|r| code(r.as_str()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Actor::account(
        p.account_id(),
        code(p.account_type().as_str())?,
        roles,
    ))
}

/// Nilai kode filter; kode di luar batas pustaka hanya dicatat namanya.
fn code_change(field: &str, v: &str) -> FieldChange {
    match Value::code(v) {
        Ok(val) => FieldChange::new(field, None, Some(val)),
        Err(_) => FieldChange::changed(field),
    }
}

fn filter_changes(f: &PaidOrderFilter, rows: usize) -> Result<Vec<FieldChange>, E> {
    let mut out = Vec::new();
    if let Some(t) = f.from {
        out.push(FieldChange::new(
            "period_from",
            None,
            Some(Value::Timestamp(t)),
        ));
    }
    if let Some(t) = f.to {
        out.push(FieldChange::new(
            "period_to",
            None,
            Some(Value::Timestamp(t)),
        ));
    }
    if let Some(u) = f.partner_id {
        out.push(FieldChange::new("partner_id", None, Some(Value::Uuid(u))));
    }
    if let Some(v) = &f.order_kind {
        out.push(code_change("order_kind", v));
    }
    if let Some(v) = &f.status {
        out.push(code_change("status", v));
    }
    let n = i64::try_from(rows).map_err(|_| E::Internal("export_row_count"))?;
    out.push(FieldChange::new("row_count", None, Some(Value::Int(n))));
    Ok(out)
}

fn export_event(
    principal: &Principal,
    context: &AuditContext,
    filter: &PaidOrderFilter,
    rows: usize,
) -> Result<AuditEvent, E> {
    let action = Code::new(EXPORT_ACTION).map_err(|_| E::Internal("export_action"))?;
    let id = Code::new(EXPORT_OBJECT_ID).map_err(|_| E::Internal("export_object"))?;
    let mut event = AuditEvent::new(
        EventCode::E12,
        action,
        actor(principal)?,
        ObjectRef::new(&EXPORT_POLICY, Some(ObjectId::Code(id))),
    )
    .outcome(Outcome::success())
    .context(context);
    for c in filter_changes(filter, rows)? {
        event = event.change(c);
    }
    Ok(event)
}

fn filename(now: OffsetDateTime) -> String {
    format!(
        "transaksi-pasien-{:04}{:02}{:02}T{:02}{:02}{:02}Z.csv",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

/// Ekspor CSV hasil filter (hanya Keuangan). Urutan gagal-tertutup: filter divalidasi, seluruh baris dibaca (lebih dari
/// [`EXPORT_MAX_ROWS`] = `422`), berkas dirender, event E-12 ditulis dan di-commit, BARU berkas dikembalikan. IP klien
/// wajib (PRD §7.2): tanpa IP event tidak dapat ditulis, jadi tidak ada berkas.
pub(super) async fn export(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    filter: &PaidOrderFilter,
) -> Result<CsvFile, E> {
    gate(principal, ROUTE_EXPORT, &[AdminSubRole::Finance])?;
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!("patient_transactions_export_client_ip_missing");
        E::Internal("client_ip_missing")
    })?;
    let rows = collect_all(pool, filter).await?;
    let body = render_csv(&rows)?;
    let context = AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    );
    let event = export_event(principal, &context, filter, rows.len())?;
    in_audited_tx(pool, clock, move |_conn| {
        Box::pin(async move { Ok::<_, Infallible>(((), vec![event])) })
    })
    .await
    .map_err(|e| match e {
        AuditedTxError::Database { .. } => E::Database,
        AuditedTxError::Audit(_) | AuditedTxError::Work(_) => {
            tracing::error!("patient_transactions_export_event_not_written");
            E::Internal("export_audit")
        }
    })?;
    Ok(CsvFile {
        filename: filename(clock.now()),
        body,
        rows: i64::try_from(rows.len()).map_err(|_| E::Internal("export_row_count"))?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundation::new_id;
    use time::macros::datetime;

    fn codes(e: E) -> Vec<(String, String)> {
        match e {
            E::Validation(v) => v.into_iter().map(|f| (f.field, f.code)).collect(),
            other => panic!("bukan validasi: {other}"),
        }
    }

    fn raw(from: Option<&str>, to: Option<&str>) -> RawFilter {
        RawFilter {
            from: from.map(str::to_string),
            to: to.map(str::to_string),
            ..RawFilter::default()
        }
    }

    // trace: US-811 AC1 (periode dalam WIB, AB-42): tanggal akhir termasuk sehari penuh WIB
    #[test]
    fn period_is_inclusive_wib_days() {
        let f = parse_filter(&raw(Some("2027-03-01"), Some("2027-03-02"))).unwrap();
        assert_eq!(f.from, Some(datetime!(2027-02-28 17:00 UTC)));
        assert_eq!(f.to, Some(datetime!(2027-03-02 17:00 UTC)));
        let one_day = parse_filter(&raw(Some("2027-03-01"), Some("2027-03-01"))).unwrap();
        assert_eq!(one_day.to, Some(datetime!(2027-03-01 17:00 UTC)));
        let open = parse_filter(&RawFilter::default()).unwrap();
        assert_eq!(open, PaidOrderFilter::default());
    }

    // trace: US-811 AC1 (filter ditolak 422, bukan ditebak)
    #[test]
    fn bad_filters_are_rejected() {
        for (f, t) in [
            ("2027-3-1", "2027-03-02"),
            ("2027-03-01", "bukan tanggal"),
            ("", "2027-03-02"),
            ("2027-02-30", "2027-03-02"),
        ] {
            assert!(parse_filter(&raw(Some(f), Some(t))).is_err(), "{f} {t}");
        }
        assert_eq!(
            codes(parse_filter(&raw(Some("2027-03-02"), Some("2027-03-01"))).unwrap_err()),
            [("to".into(), "out_of_range".into())]
        );
        assert_eq!(
            codes(parse_filter(&raw(Some("2026-01-01"), Some("2027-01-02"))).unwrap_err()),
            [("to".into(), "out_of_range".into())],
            "367 hari"
        );
        assert!(parse_filter(&raw(Some("2026-01-01"), Some("2027-01-01"))).is_ok());
        for (k, s) in [("clinic", None), ("", None), ("clinic_registration ", None)] {
            let r = RawFilter {
                order_kind: Some(k.into()),
                status: s,
                ..RawFilter::default()
            };
            assert_eq!(
                codes(parse_filter(&r).unwrap_err()),
                [("order_kind".into(), "invalid_format".into())],
                "{k}"
            );
        }
        for s in ["awaiting_payment", "expired", "Confirmed", ""] {
            let r = RawFilter {
                status: Some(s.into()),
                ..RawFilter::default()
            };
            assert_eq!(
                codes(parse_filter(&r).unwrap_err()),
                [("status".into(), "invalid_format".into())],
                "{s}"
            );
        }
        let r = RawFilter {
            partner_id: Some("x".into()),
            ..RawFilter::default()
        };
        assert_eq!(
            codes(parse_filter(&r).unwrap_err()),
            [("partner_id".into(), "invalid_format".into())]
        );
        let ok = RawFilter {
            order_kind: Some("lab_registration".into()),
            status: Some("completed".into()),
            partner_id: Some(new_id().hyphenated().to_string()),
            ..RawFilter::default()
        };
        assert!(parse_filter(&ok).is_ok());
    }

    #[test]
    fn cursor_and_page_size_reject_garbage() {
        let p = (datetime!(2027-03-01 01:02:03.456789 UTC), new_id());
        assert_eq!(parse_cursor(&cursor(p)).unwrap(), p);
        let nil = "00000000-0000-0000-0000-000000000000";
        for bad in ["", "x", "1.x", &format!("x.{nil}"), "1.2.3"] {
            assert_eq!(
                codes(parse_cursor(bad).unwrap_err()),
                [("cursor".into(), "invalid_format".into())],
                "{bad}"
            );
        }
        assert_eq!(page_size(None).unwrap(), DEFAULT_PAGE);
        for n in [0, -1, MAX_PAGE + 1] {
            assert!(page_size(Some(n)).is_err(), "{n}");
        }
    }

    fn order(id: Uuid, name: &str) -> PaidOrder {
        PaidOrder {
            event_id: new_id(),
            paid_at: datetime!(2027-03-01 03:00 UTC),
            order_id: id,
            order_number: "RS-270301-ABCDEF".into(),
            order_kind: "clinic_registration".into(),
            partner_id: new_id(),
            partner_name: name.into(),
            status: "confirmed".into(),
        }
    }

    fn lock(order_id: Uuid, total: i64) -> LockAmounts {
        LockAmounts {
            lock_id: new_id(),
            order_id,
            partner_price_idr: total - 10_000,
            margin_idr: 10_000,
            shipping_fee_idr: 0,
            transaction_fee_idr: 0,
            mdr_idr: Some(700),
            partner_share_idr: total - 10_700,
            total_idr: total,
        }
    }

    fn capture(order_id: Uuid, lock: &LockAmounts, amount: i64) -> CaptureRow {
        CaptureRow {
            patient_order_id: order_id,
            amount_idr: amount,
            order_price_lock_id: lock.lock_id,
            payment_method_code: "QRIS".into(),
            gateway_provider: "doku".into(),
        }
    }

    // trace: US-811 AC1 (laporan uang tidak melewatkan atau mengarang baris: data tidak konsisten = 500)
    #[test]
    fn inconsistent_data_fails_closed() {
        let id = new_id();
        let l = lock(id, 110_000);
        let ok = assemble(
            vec![order(id, "Klinik Uji")],
            &[capture(id, &l, 110_000)],
            &[l],
        )
        .unwrap();
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].payment_method_code, "QRIS");
        assert!(matches!(
            assemble(vec![order(id, "K")], &[], &[l]),
            Err(E::Internal("capture_missing"))
        ));
        assert!(matches!(
            assemble(vec![order(id, "K")], &[capture(id, &l, 110_000)], &[]),
            Err(E::Internal("price_lock_missing"))
        ));
        assert!(matches!(
            assemble(vec![order(id, "K")], &[capture(id, &l, 109_999)], &[l]),
            Err(E::Internal("amount_inconsistent"))
        ));
        let other = lock(new_id(), 110_000);
        assert!(matches!(
            assemble(
                vec![order(id, "K")],
                &[capture(id, &other, 110_000)],
                &[other]
            ),
            Err(E::Internal("amount_inconsistent"))
        ));
    }

    // trace: US-811 AC1 (angka ringkasan = jumlah komponen), AC3 (CSV)
    #[test]
    fn summary_and_csv_follow_the_rows() {
        let (a, b) = (new_id(), new_id());
        let (la, lb) = (lock(a, 110_000), lock(b, 55_000));
        let rows = assemble(
            vec![order(a, "Klinik A"), order(b, "=HYPERLINK(\"x\")")],
            &[capture(a, &la, 110_000), capture(b, &lb, 55_000)],
            &[la, lb],
        )
        .unwrap();
        let s = summarize(&rows).unwrap();
        assert_eq!(s.transaction_count, 2);
        assert_eq!(s.total_idr, 165_000);
        assert_eq!(s.margin_idr, 20_000);
        assert_eq!(s.mdr_idr, 1_400);
        assert_eq!(s.partner_share_idr, 165_000 - 21_400);
        assert_eq!(s.partner_price_idr + s.margin_idr, s.total_idr);
        let csv = render_csv(&rows).unwrap();
        assert!(csv.starts_with('\u{FEFF}'));
        assert_eq!(csv.matches("\r\n").count(), 3, "judul + dua baris");
        assert!(csv.contains("\"2027-03-01 10:00:00\""), "WIB: {csv}");
        // Formula dinetralkan (SRC-407).
        assert!(csv.contains("\"'=HYPERLINK(\"\"x\"\")\""), "{csv}");
    }

    #[test]
    fn summary_overflow_is_an_error_not_a_wraparound() {
        assert!(matches!(add(i64::MAX, 1), Err(E::Internal("sum_overflow"))));
    }

    #[test]
    fn export_policy_and_filename_are_well_formed() {
        assert!(EXPORT_POLICY.validate().is_ok());
        let t = OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap();
        assert_eq!(filename(t), "transaksi-pasien-20270115T080000Z.csv");
    }
}
