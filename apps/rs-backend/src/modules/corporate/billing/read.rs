//! Pembacaan invoice B2B (CR-047 Paket 5b, US-1909 AC1, AC4, AC5): daftar dan detail untuk HR perusahaannya,
//! daftar lintas perusahaan untuk Keuangan, dan daftar satu perusahaan untuk Verifikator (US-1916 AC1).
//!
//! Isolasi tenant (ADR-028 butir 1, US-1909 AC4): perusahaan HR selalu dari `CorporateScope`. Daftar memfilter
//! perusahaan di query. Detail menerima ID (UUID) atau nomor invoice; pemiliknya dibaca lebih dulu lalu
//! `authz::corporate_object` memutuskan (invoice perusahaan lain = `404` yang sama dengan tidak ada, percobaannya dicatat
//! di security log), kemudian isi dibaca dengan filter perusahaan lagi (pertahanan berlapis).
//!
//! Status "Lewat jatuh tempo" diturunkan saat dibaca dari jam server ([`super::domain::effective_status`],
//! KEPUTUSAN-1371). Baca daftar dan detail tidak dicatat di audit (tanpa data pribadi orang; pola detail pesanan);
//! unduhan berkas dicatat E-12 di [`super::document`].

use super::domain::{InvoiceStatus, effective_status, wib_date};
use super::repo::{self, InvoiceDetailRow, InvoiceListRow};
use super::tax_invoice_ref::{self, ActiveTaxInvoiceRef};
use crate::modules::corporate::domain::QueueCursor;
use crate::modules::corporate::error::CorporateError;
use authz::{CorporateClientStatus, CorporateScope, corporate_object};
use envelope::{FieldError, Meta};
use foundation::{Clock, Uuid};
use sqlx::PgPool;
use time::{Date, OffsetDateTime};

/// Pola rute detail (pencatatan percobaan lintas perusahaan; bukan URL berisi ID).
pub(super) const DETAIL_ROUTE: &str = "/v1/corporate/invoices/{b2b_invoice_id}";
/// Pola rute unduhan.
pub(super) const DOCUMENT_ROUTE: &str = "/v1/corporate/invoices/{b2b_invoice_id}/document";

const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;

/// Alfabet bagian acak nomor invoice (KEPUTUSAN-1320, sama dengan `domain::ALPHABET`).
const NUMBER_ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Rujukan invoice di path: ID (UUID) atau nomor `IV-YYMMDD-XXXXXX` (US-1909 AC4: "dengan ID atau nomornya").
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum InvoiceRef {
    Id(Uuid),
    Number(String),
}

impl InvoiceRef {
    /// Bentuk lain (termasuk nomor huruf kecil) = `None`, dijawab `404` seperti invoice yang tidak ada.
    pub(super) fn parse(raw: &str) -> Option<Self> {
        if let Ok(id) = Uuid::parse_str(raw) {
            return Some(Self::Id(id));
        }
        let b = raw.as_bytes();
        let ok = b.len() == 16
            && b.starts_with(b"IV-")
            && b.get(3..9)
                .is_some_and(|d| d.iter().all(u8::is_ascii_digit))
            && b.get(9) == Some(&b'-')
            && b.get(10..)
                .is_some_and(|t| t.iter().all(|c| NUMBER_ALPHABET.contains(c)));
        ok.then(|| Self::Number(raw.to_string()))
    }
}

/// Satu invoice di daftar.
pub(super) struct InvoiceSummaryView {
    pub(super) id: Uuid,
    pub(super) number: String,
    pub(super) corporate_client_id: Uuid,
    pub(super) company_legal_name: String,
    pub(super) corporate_order_id: Uuid,
    pub(super) service_name: String,
    pub(super) issue_date: Date,
    pub(super) due_date: Date,
    pub(super) total_idr: i64,
    pub(super) status: InvoiceStatus,
    pub(super) replaces_number: Option<String>,
}

/// Satu baris invoice (tanpa peserta, AB-87).
pub(super) struct InvoiceLineView {
    pub(super) line_no: i32,
    pub(super) description: String,
    pub(super) quantity: i32,
    pub(super) unit_price_idr: i64,
    pub(super) amount_idr: i64,
}

/// Rujukan invoice lain di rantai pengganti (perusahaan yang sama).
pub(super) struct InvoiceLinkView {
    pub(super) id: Uuid,
    pub(super) number: String,
}

/// Klinik pelaksana sebagai penyedia jasa dan penerbit invoice (US-1909 AC1, salinan saat terbit).
pub(super) struct InvoiceIssuerView {
    pub(super) legal_name: String,
    pub(super) address: String,
    /// NPWP klinik bila ada (Terbatas: tidak pernah ke log maupun audit).
    pub(super) npwp: Option<String>,
}

/// PPN satu pihak: dikenakan atau tidak, tanpa alasan (status PKP dan pembebasan data internal, review B-1 CR-057).
pub(super) struct PartyTaxView {
    pub(super) charged: bool,
    pub(super) tax_idr: i64,
}

/// Rincian harga klinik dan biaya platform Ruang Sehat (US-1909 AC1, AB-13 pengecualian korporat) dari harga dan pajak
/// terkunci pesanan (AB-81), sama dengan ringkasan sebelum konfirmasi (US-1906 AC1).
pub(super) struct InvoiceBreakdownView {
    pub(super) partner_unit_price_idr: i64,
    pub(super) platform_fee_unit_idr: i64,
    pub(super) billed_participants: i32,
    pub(super) partner_tax: PartyTaxView,
    pub(super) platform_tax: PartyTaxView,
}

impl InvoiceBreakdownView {
    pub(super) fn partner_amount_idr(&self) -> i64 {
        self.partner_unit_price_idr
            .saturating_mul(i64::from(self.billed_participants))
    }

    pub(super) fn platform_fee_amount_idr(&self) -> i64 {
        self.platform_fee_unit_idr
            .saturating_mul(i64::from(self.billed_participants))
    }
}

/// Detail invoice untuk HR (US-1909 AC1).
pub(super) struct InvoiceDetailView {
    pub(super) id: Uuid,
    pub(super) number: String,
    pub(super) corporate_order_id: Uuid,
    pub(super) status: InvoiceStatus,
    pub(super) issued_at: OffsetDateTime,
    pub(super) issue_date: Date,
    pub(super) payment_term_days: i32,
    pub(super) due_date: Date,
    pub(super) company_legal_name: String,
    pub(super) company_npwp: String,
    pub(super) company_office_address: String,
    /// Penerbit klinik; `None` untuk invoice lama sebelum CR-057 Paket 4A (diterbitkan tanpa salinan penerbit).
    pub(super) issuer: Option<InvoiceIssuerView>,
    /// Rincian per pihak; hanya untuk invoice atas nama klinik (ada penerbit).
    pub(super) breakdown: Option<InvoiceBreakdownView>,
    pub(super) lines: Vec<InvoiceLineView>,
    pub(super) subtotal_idr: i64,
    pub(super) tax_treatment: String,
    pub(super) tax_rate_bp: i32,
    pub(super) tax_idr: i64,
    pub(super) total_idr: i64,
    pub(super) replaces: Option<InvoiceLinkView>,
    pub(super) replaced_by: Option<InvoiceLinkView>,
    /// Nomor faktur pajak klinik yang berlaku, bila sudah dicatat Keuangan (US-1926 AC4).
    pub(super) tax_invoice: Option<ActiveTaxInvoiceRef>,
}

fn db(_: sqlx::Error) -> CorporateError {
    // Pesan sqlx dapat memuat isi baris (DETAIL, termasuk NPWP salinan); tidak diteruskan (TD-03).
    CorporateError::Database
}

fn corrupt(what: &'static str) -> CorporateError {
    tracing::error!(error = what, "b2b_invoice_row_invalid");
    CorporateError::Internal("b2b_invoice_row_invalid")
}

fn page_size(limit: Option<i64>) -> Result<i64, CorporateError> {
    match limit {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => Ok(n),
        Some(_) => Err(CorporateError::Validation(vec![FieldError::new(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 100",
        )])),
    }
}

/// Pertahanan berlapis: middleware kebijakan `corporate_hr` sudah hanya meloloskan perusahaan Aktif.
pub(super) fn require_active(scope: &CorporateScope) -> Result<(), CorporateError> {
    if scope.client_status() == CorporateClientStatus::Active {
        Ok(())
    } else {
        Err(CorporateError::Forbidden)
    }
}

fn status_of(stored: &str, due: Date, today: Date) -> Result<InvoiceStatus, CorporateError> {
    let s = InvoiceStatus::parse(stored).ok_or_else(|| corrupt("status"))?;
    Ok(effective_status(s, due, today))
}

fn summary(r: InvoiceListRow, today: Date) -> Result<InvoiceSummaryView, CorporateError> {
    Ok(InvoiceSummaryView {
        status: status_of(&r.status, r.due_date, today)?,
        id: r.id,
        number: r.invoice_number,
        corporate_client_id: r.corporate_client_id,
        company_legal_name: r.company_legal_name,
        corporate_order_id: r.corporate_order_id,
        service_name: r.service_name,
        issue_date: r.issue_date,
        due_date: r.due_date,
        total_idr: r.total_idr,
        replaces_number: r.replaces_invoice_number,
    })
}

fn page(
    mut rows: Vec<InvoiceListRow>,
    limit: i64,
    today: Date,
) -> Result<(Vec<InvoiceSummaryView>, Meta), CorporateError> {
    let has_more = i64::try_from(rows.len()).map_or(true, |n| n > limit);
    rows.truncate(usize::try_from(limit).map_err(|_| CorporateError::Internal("limit"))?);
    let next_cursor = if has_more {
        rows.last()
            .map(|r| QueueCursor::after(r.issued_at, r.id).encode())
    } else {
        None
    };
    let items = rows
        .into_iter()
        .map(|r| summary(r, today))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// Daftar invoice perusahaan pemanggil, terbaru dulu (KR-27).
pub(super) async fn list(
    pool: &PgPool,
    clock: &dyn Clock,
    scope: &CorporateScope,
    cursor: Option<QueueCursor>,
    limit: Option<i64>,
) -> Result<(Vec<InvoiceSummaryView>, Meta), CorporateError> {
    require_active(scope)?;
    client_page(pool, clock, scope.corporate_client_id(), cursor, limit).await
}

/// Satu halaman invoice perusahaan `client_id` (filter perusahaan di query, ADR-028 butir 1).
async fn client_page(
    pool: &PgPool,
    clock: &dyn Clock,
    client_id: Uuid,
    cursor: Option<QueueCursor>,
    limit: Option<i64>,
) -> Result<(Vec<InvoiceSummaryView>, Meta), CorporateError> {
    let limit = page_size(limit)?;
    let rows = repo::list_for_client(
        pool,
        client_id,
        cursor.map(|c| c.submitted_at),
        cursor.map(|c| c.id),
        limit.saturating_add(1),
    )
    .await
    .map_err(db)?;
    page(rows, limit, wib_date(clock.now()))
}

/// Invoice satu perusahaan untuk panel Daftar perusahaan Verifikator (US-1916 AC1 "pesanan dan invoice", TD-643),
/// terbaru dulu, berhalaman kursor, dengan bentuk dan status yang sama dengan daftar HR (Terbit yang melewati jatuh
/// tempo dibaca Lewat jatuh tempo). Perusahaan tidak ada atau terhapus = `NotFound`. Tanpa NPWP, alamat, rekening,
/// peserta, dan audit baca (sama dengan daftar Keuangan).
pub(super) async fn list_for_company(
    pool: &PgPool,
    clock: &dyn Clock,
    client_id: Uuid,
    cursor: Option<QueueCursor>,
    limit: Option<i64>,
) -> Result<(Vec<InvoiceSummaryView>, Meta), CorporateError> {
    crate::modules::corporate::repo::live_client_status(pool, client_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)?;
    client_page(pool, clock, client_id, cursor, limit).await
}

/// Daftar invoice semua perusahaan untuk Keuangan (TD-441), terbaru dulu. `status` (CR-055) menyaring menurut status
/// yang dilihat pengguna (Terbit yang melewati jatuh tempo = Lewat jatuh tempo), dengan tanggal WIB yang sama dengan
/// status di setiap item.
pub(super) async fn list_all(
    pool: &PgPool,
    clock: &dyn Clock,
    cursor: Option<QueueCursor>,
    limit: Option<i64>,
    status: Option<InvoiceStatus>,
) -> Result<(Vec<InvoiceSummaryView>, Meta), CorporateError> {
    let limit = page_size(limit)?;
    let today = wib_date(clock.now());
    let rows = repo::list_all(
        pool,
        cursor.map(|c| c.submitted_at),
        cursor.map(|c| c.id),
        limit.saturating_add(1),
        status.map(InvoiceStatus::as_str),
        today,
    )
    .await
    .map_err(db)?;
    page(rows, limit, today)
}

/// Banyaknya invoice di kartu "Invoice lewat jatuh tempo" Beranda staf (batas tampilan, bukan angka bisnis; daftar
/// lengkap lewat `GET /backoffice/v1/corporate-invoices?status=overdue`).
pub(super) const OVERDUE_ITEMS: i64 = 5;

/// Satu invoice lewat jatuh tempo.
pub(super) struct OverdueItemView {
    pub(super) id: Uuid,
    pub(super) number: String,
    pub(super) company_legal_name: String,
    pub(super) due_date: Date,
    pub(super) total_idr: i64,
    pub(super) days_overdue: i64,
}

/// Ringkasan invoice lewat jatuh tempo lintas perusahaan.
pub(super) struct OverdueSummaryView {
    pub(super) as_of_date: Date,
    pub(super) count: i64,
    pub(super) total_idr: i64,
    pub(super) items: Vec<OverdueItemView>,
}

/// Hari kalender sejak jatuh tempo menurut tanggal WIB `today`; jatuh tempo hari ini = 0 (belum lewat).
pub(super) fn days_overdue(due_date: Date, today: Date) -> i64 {
    (today - due_date).whole_days().max(0)
}

/// Ringkasan invoice lewat jatuh tempo semua perusahaan untuk Beranda staf (CR-055; aturan KEPUTUSAN-1561). Tidak
/// dicatat di audit (tanpa data pribadi; isi sama dengan daftar Keuangan yang juga tidak dicatat).
pub(super) async fn overdue_summary(
    pool: &PgPool,
    clock: &dyn Clock,
) -> Result<OverdueSummaryView, CorporateError> {
    let today = wib_date(clock.now());
    let totals = repo::overdue_totals(pool, today).await.map_err(db)?;
    let items = repo::overdue_invoices(pool, today, OVERDUE_ITEMS)
        .await
        .map_err(db)?
        .into_iter()
        .map(|r| OverdueItemView {
            days_overdue: days_overdue(r.due_date, today),
            id: r.id,
            number: r.invoice_number,
            company_legal_name: r.company_legal_name,
            due_date: r.due_date,
            total_idr: r.total_idr,
        })
        .collect();
    Ok(OverdueSummaryView {
        as_of_date: today,
        count: totals.count,
        total_idr: totals.total_idr,
        items,
    })
}

/// Menentukan invoice dan perusahaannya dari rujukan path: pemilik dibaca tanpa filter, lalu
/// `authz::corporate_object` (perusahaan lain = `NotFound`, tercatat). Bentuk tidak sah = `NotFound`.
pub(super) async fn resolve(
    pool: &PgPool,
    scope: &CorporateScope,
    raw: &str,
    route: &'static str,
) -> Result<(Uuid, Uuid), CorporateError> {
    require_active(scope)?;
    let owner = match InvoiceRef::parse(raw).ok_or(CorporateError::NotFound)? {
        InvoiceRef::Id(id) => repo::invoice_owner(pool, id)
            .await
            .map_err(db)?
            .map(|c| (id, c)),
        InvoiceRef::Number(n) => repo::invoice_owner_by_number(pool, &n).await.map_err(db)?,
    };
    corporate_object(scope, route, owner, |(_, c)| *c).map_err(|_| CorporateError::NotFound)
}

fn link(id: Option<Uuid>, number: Option<String>) -> Option<InvoiceLinkView> {
    match (id, number) {
        (Some(id), Some(number)) => Some(InvoiceLinkView { id, number }),
        _ => None,
    }
}

/// Penerbit dan rincian per pihak. Rekening tujuan tidak pernah dibaca untuk HR (US-1909 AC7): invoice lama yang masih
/// memuat rekening tampil tanpa rekening karena transfer manual tidak dipakai untuk korporat (ADR-036 butir 11).
fn issuer_and_breakdown(
    r: &InvoiceDetailRow,
) -> Result<(Option<InvoiceIssuerView>, Option<InvoiceBreakdownView>), CorporateError> {
    let (Some(legal_name), Some(address)) = (&r.issuer_legal_name, &r.issuer_address) else {
        return Ok((None, None));
    };
    let party = |applies: Option<bool>, tax_idr: i64| PartyTaxView {
        // Pesanan tanpa kunci pajak per pihak (sebelum CR-057 Paket 1B): dikenakan bila nominalnya ada.
        charged: applies.unwrap_or(tax_idr > 0),
        tax_idr,
    };
    if r.billed_participants < 1 || r.unit_margin_idr < 0 || r.partner_unit_price_idr < 0 {
        return Err(corrupt("price_lock_breakdown"));
    }
    Ok((
        Some(InvoiceIssuerView {
            legal_name: legal_name.clone(),
            address: address.clone(),
            npwp: r.issuer_npwp.clone(),
        }),
        Some(InvoiceBreakdownView {
            partner_unit_price_idr: r.partner_unit_price_idr,
            platform_fee_unit_idr: r.unit_margin_idr,
            billed_participants: r.billed_participants,
            partner_tax: party(r.partner_tax_applies, r.partner_tax_idr),
            platform_tax: party(r.platform_tax_applies, r.platform_tax_idr),
        }),
    ))
}

fn detail_view(
    r: InvoiceDetailRow,
    lines: Vec<InvoiceLineView>,
    tax_invoice: Option<ActiveTaxInvoiceRef>,
    today: Date,
) -> Result<InvoiceDetailView, CorporateError> {
    let (issuer, breakdown) = issuer_and_breakdown(&r)?;
    Ok(InvoiceDetailView {
        issuer,
        breakdown,
        status: status_of(&r.status, r.due_date, today)?,
        replaces: link(r.replaces_invoice_id, r.replaces_invoice_number),
        replaced_by: link(r.replaced_by_invoice_id, r.replaced_by_invoice_number),
        id: r.id,
        number: r.invoice_number,
        corporate_order_id: r.corporate_order_id,
        issued_at: r.issued_at,
        issue_date: r.issue_date,
        payment_term_days: r.payment_term_days,
        due_date: r.due_date,
        company_legal_name: r.company_legal_name,
        company_npwp: r.company_npwp,
        company_office_address: r.company_office_address,
        lines,
        subtotal_idr: r.subtotal_idr,
        tax_treatment: r.tax_treatment,
        tax_rate_bp: r.tax_rate_bp,
        tax_idr: r.tax_idr,
        total_idr: r.total_idr,
        tax_invoice,
    })
}

/// Detail invoice `id` milik perusahaan `client_id` yang sudah diputuskan [`resolve`].
pub(super) async fn load_detail(
    pool: &PgPool,
    clock: &dyn Clock,
    client_id: Uuid,
    id: Uuid,
) -> Result<InvoiceDetailView, CorporateError> {
    let row = repo::find_invoice(pool, client_id, id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)?;
    let mut rows = repo::invoice_lines(pool, client_id, id).await.map_err(db)?;
    if rows.is_empty() {
        // TD-800 (pola KEPUTUSAN-1880): invoice yang tercantum di daftar tetap dapat dibuka. Skema tidak menjamin baris;
        // baris ke-1 disusun ulang dari harga terkunci (sumber yang sama dengan saat terbit) dan anomali dicatat.
        tracing::warn!(invoice_id = %id, "b2b_invoice_without_lines");
        rows = repo::line_from_price_lock(pool, client_id, id)
            .await
            .map_err(db)?
            .into_iter()
            .collect();
    }
    if rows.is_empty() {
        return Err(corrupt("lines_empty"));
    }
    let lines: Vec<InvoiceLineView> = rows
        .into_iter()
        .map(|l| InvoiceLineView {
            line_no: l.line_no,
            description: l.description,
            quantity: l.quantity,
            unit_price_idr: l.unit_price_idr,
            amount_idr: l.amount_idr,
        })
        .collect();
    let tax_invoice = tax_invoice_ref::active_for_company(pool, client_id, id).await?;
    detail_view(row, lines, tax_invoice, wib_date(clock.now()))
}

/// Detail invoice perusahaan pemanggil dengan ID atau nomor (KR-28).
pub(super) async fn detail(
    pool: &PgPool,
    clock: &dyn Clock,
    scope: &CorporateScope,
    raw: &str,
) -> Result<InvoiceDetailView, CorporateError> {
    let (id, client_id) = resolve(pool, scope, raw, DETAIL_ROUTE).await?;
    load_detail(pool, clock, client_id, id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    // trace: CR-055 (invoice lewat jatuh tempo Beranda staf), KEPUTUSAN-1561: jatuh tempo hari ini belum lewat
    #[test]
    fn days_overdue_counts_wib_calendar_days_after_the_due_date() {
        let today = date!(2026 - 12 - 08);
        assert_eq!(days_overdue(date!(2026 - 12 - 08), today), 0);
        assert_eq!(days_overdue(date!(2026 - 12 - 07), today), 1);
        assert_eq!(days_overdue(date!(2026 - 11 - 08), today), 30);
        assert_eq!(days_overdue(date!(2026 - 12 - 09), today), 0);
    }

    // trace: US-1909 AC4 (ID atau nomor), KEPUTUSAN-1320 (bentuk nomor), KEPUTUSAN-1372
    #[test]
    fn invoice_reference_accepts_a_uuid_or_a_well_formed_number_only() {
        let id = foundation::new_id();
        assert_eq!(
            InvoiceRef::parse(&id.hyphenated().to_string()),
            Some(InvoiceRef::Id(id))
        );
        assert_eq!(
            InvoiceRef::parse("IV-261206-7K3QXP"),
            Some(InvoiceRef::Number("IV-261206-7K3QXP".into()))
        );
        for bad in [
            "",
            "iv-261206-7k3qxp",
            "IV-261206-7K3QX",
            "IV-261206-7K3QXPP",
            "IV-2612A6-7K3QXP",
            "IV-261206-7K3QXI",
            "IV-261206-7K3QXO",
            "IV_261206_7K3QXP",
            "IV-261206-7K3QX%",
            "../IV-261206-7K3QXP",
            "IV-261206-７K3QXP",
        ] {
            assert_eq!(InvoiceRef::parse(bad), None, "{bad}");
        }
    }
}
