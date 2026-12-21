//! Satu-satunya tempat SQL invoice B2B (CR-047 Paket 5a): `b2b_invoice` (T), `b2b_invoice_line` (T),
//! `b2b_invoice_status_event` (R), `b2b_invoice_state` (P), migrasi `20261206810000`. Tabel T dan R hanya `INSERT`
//! (ADR-004, ADR-008); proyeksi hanya lewat [`InvoiceStatusStore`]. Pembacaan untuk HR selalu memfilter
//! `corporate_client_id` perusahaan sesi (ADR-028 butir 1).

use super::domain::{InvoiceActorKind, InvoiceStatus};
use foundation::{CorrelationId, Uuid};
use sqlx::{PgConnection, PgPool};
use status_flow::{Appended, Current, StatusStore, Step};
use time::{Date, OffsetDateTime};

/// Nama constraint unik nomor invoice: pelanggarannya = nomor acak bentrok, bangkitkan ulang (skema fisik §8).
pub(super) const INVOICE_NUMBER_UNIQUE: &str = "uq_b2b_invoice_invoice_number";

/// Galat repository.
#[derive(Debug)]
pub(in crate::modules::corporate) enum InvoiceRepoError {
    /// Galat database (pesan sqlx tidak diteruskan, dapat memuat isi baris; TD-03).
    Database,
    /// Nilai di luar CHECK database (tidak seharusnya terjadi).
    Corrupt,
    /// Invoice tidak ada atau milik perusahaan lain.
    NotFound,
}

impl std::fmt::Display for InvoiceRepoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database => f.write_str("database"),
            Self::Corrupt => f.write_str("baris rusak"),
            Self::NotFound => f.write_str("invoice tidak ditemukan"),
        }
    }
}

fn map_db(_: sqlx::Error) -> InvoiceRepoError {
    InvoiceRepoError::Database
}

/// Data perusahaan yang disalin ke invoice saat terbit (KEPUTUSAN-1323). NPWP tidak pernah ke log/audit.
pub(super) struct CompanySnapshot {
    pub(super) legal_name: String,
    pub(super) npwp: String,
    pub(super) office_address: String,
}

/// Data perusahaan `client_id` (belum terhapus) di transaksi pemanggil.
pub(super) async fn company_snapshot(
    conn: &mut PgConnection,
    client_id: Uuid,
) -> Result<Option<CompanySnapshot>, sqlx::Error> {
    sqlx::query_as!(
        CompanySnapshot,
        "SELECT legal_name, npwp, office_address FROM app.corporate_client \
         WHERE id = $1 AND deleted_at IS NULL",
        client_id,
    )
    .fetch_optional(conn)
    .await
}

/// Nominal harga terkunci pesanan yang disalin ke invoice (AB-81; tanpa harga rekanan dan margin, AB-13).
pub(super) struct LockAmounts {
    pub(super) service_name: String,
    pub(super) billed_participants: i32,
    pub(super) unit_price_idr: i64,
    pub(super) subtotal_idr: i64,
    pub(super) tax_treatment: String,
    pub(super) tax_rate_bp: i32,
    pub(super) tax_idr: i64,
    pub(super) total_idr: i64,
}

/// Harga terkunci pesanan `order_id` milik perusahaan `client_id`, di transaksi pemanggil.
pub(super) async fn lock_amounts(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Option<LockAmounts>, sqlx::Error> {
    sqlx::query_as!(
        LockAmounts,
        "SELECT l.service_name, l.billed_participants, l.unit_price_idr, l.subtotal_idr, l.tax_treatment, \
                l.tax_rate_bp, l.tax_idr, l.total_idr \
         FROM app.corporate_order_price_lock l \
         JOIN app.corporate_order o ON o.id = l.corporate_order_id \
         WHERE l.corporate_order_id = $1 AND o.corporate_client_id = $2",
        order_id,
        client_id,
    )
    .fetch_optional(conn)
    .await
}

/// Invoice baru (header). Nominal dari [`LockAmounts`]. Tanpa rekening tujuan: invoice diterbitkan atas nama klinik dan
/// dibayar lewat payment gateway (US-1909 AC7, ADR-036 butir 3); penerbitnya disalin lewat [`insert_issuer`] di transaksi
/// yang sama (constraint trigger `ck_b2b_invoice_issuer_required`).
pub(super) struct NewInvoice<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) invoice_number: &'a str,
    pub(super) corporate_client_id: Uuid,
    pub(super) corporate_order_id: Uuid,
    pub(super) replaces_invoice_id: Option<Uuid>,
    pub(super) issued_at: OffsetDateTime,
    pub(super) issue_date: Date,
    pub(super) payment_term_days: i32,
    pub(super) due_date: Date,
    pub(super) company: &'a CompanySnapshot,
    pub(super) amounts: &'a LockAmounts,
}

/// Menyisipkan header invoice. Nomor bentrok = galat database dengan constraint [`INVOICE_NUMBER_UNIQUE`].
pub(super) async fn insert_invoice(
    conn: &mut PgConnection,
    i: &NewInvoice<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.b2b_invoice \
             (id, created_by, invoice_number, corporate_client_id, corporate_order_id, replaces_invoice_id, issued_at, \
              issue_date, payment_term_days, due_date, company_legal_name, company_npwp, company_office_address, \
              subtotal_idr, tax_treatment, tax_rate_bp, tax_idr, total_idr) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18)",
        i.id,
        i.created_by,
        i.invoice_number,
        i.corporate_client_id,
        i.corporate_order_id,
        i.replaces_invoice_id,
        i.issued_at,
        i.issue_date,
        i.payment_term_days,
        i.due_date,
        i.company.legal_name,
        i.company.npwp,
        i.company.office_address,
        i.amounts.subtotal_idr,
        i.amounts.tax_treatment,
        i.amounts.tax_rate_bp,
        i.amounts.tax_idr,
        i.amounts.total_idr,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Identitas klinik pelaksana yang disalin ke invoice saat terbit (US-1909 AC1, ADR-036 butir 3). Nama dan alamat dari
/// modul Katalog, NPWP dari profil pajak klinik yang dikunci saat konfirmasi (`corporate_order_tax_lock`), `None` bila
/// tidak ada; berklasifikasi Terbatas, tidak pernah ke log maupun audit.
pub(super) struct IssuerSource {
    pub(super) partner_id: Uuid,
    pub(super) legal_name: String,
    pub(super) address_line: String,
    pub(super) city_name: String,
    pub(super) province_name: String,
    pub(super) postal_code: Option<String>,
    pub(super) npwp: Option<String>,
}

impl IssuerSource {
    /// Alamat satu baris: baris alamat, kota, provinsi, dan kode pos bila ada.
    pub(super) fn address(&self) -> String {
        let mut a = format!(
            "{}, {}, {}",
            self.address_line.trim(),
            self.city_name.trim(),
            self.province_name.trim()
        );
        if let Some(p) = self
            .postal_code
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            a.push(' ');
            a.push_str(p);
        }
        a
    }
}

/// Klinik harga terkunci dan profil pajak klinik terkunci pesanan `order_id` milik perusahaan `client_id`, di transaksi
/// pemanggil. `None` = tidak ada harga terkunci untuk pasangan itu.
pub(super) struct IssuerLock {
    pub(super) partner_id: Uuid,
    pub(super) partner_tax_profile_id: Option<Uuid>,
}

pub(super) async fn issuer_lock(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Option<IssuerLock>, sqlx::Error> {
    sqlx::query_as!(
        IssuerLock,
        r#"SELECT l.partner_id, t.partner_tax_profile_id AS "partner_tax_profile_id?"
           FROM app.corporate_order_price_lock l
           JOIN app.corporate_order o ON o.id = l.corporate_order_id
           LEFT JOIN app.corporate_order_tax_lock t ON t.corporate_order_id = l.corporate_order_id
           WHERE l.corporate_order_id = $1 AND o.corporate_client_id = $2"#,
        order_id,
        client_id,
    )
    .fetch_optional(conn)
    .await
}

/// Menyisipkan salinan penerbit invoice `invoice_id` (T, 1:1). Penjaga database `tg_b2b_inv_issuer_guard`.
pub(super) async fn insert_issuer(
    conn: &mut PgConnection,
    id: Uuid,
    created_by: Uuid,
    invoice_id: Uuid,
    client_id: Uuid,
    s: &IssuerSource,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.b2b_invoice_issuer \
             (id, created_by, b2b_invoice_id, corporate_client_id, partner_id, issuer_legal_name, issuer_address, \
              issuer_npwp) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        id,
        created_by,
        invoice_id,
        client_id,
        s.partner_id,
        s.legal_name.trim(),
        s.address(),
        s.npwp,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Menyisipkan satu baris invoice (tanpa peserta, AB-87): uraian paket, jumlah ditagih, harga per peserta.
pub(super) async fn insert_line(
    conn: &mut PgConnection,
    id: Uuid,
    created_by: Uuid,
    invoice_id: Uuid,
    a: &LockAmounts,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.b2b_invoice_line \
             (id, created_by, b2b_invoice_id, line_no, description, quantity, unit_price_idr, amount_idr) \
         VALUES ($1, $2, $3, 1, $4, $5, $6, $7)",
        id,
        created_by,
        invoice_id,
        a.service_name,
        a.billed_participants,
        a.unit_price_idr,
        a.subtotal_idr,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Invoice yang dikunci untuk pembatalan (backoffice; tanpa filter tenant karena Keuangan lintas perusahaan).
pub(super) struct LockedInvoice {
    pub(super) id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) corporate_order_id: Uuid,
    pub(super) status: String,
    pub(super) version: i32,
}

/// Mengunci proyeksi invoice `id` (`FOR UPDATE`) di transaksi pemanggil, sehingga dua pembatalan bersamaan berurutan.
pub(super) async fn lock_invoice(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<LockedInvoice>, sqlx::Error> {
    sqlx::query_as!(
        LockedInvoice,
        "SELECT i.id, i.corporate_client_id, i.corporate_order_id, s.status, s.version \
         FROM app.b2b_invoice i \
         JOIN app.b2b_invoice_state s ON s.b2b_invoice_id = i.id AND s.corporate_client_id = i.corporate_client_id \
         WHERE i.id = $1 \
         FOR UPDATE OF s",
        id,
    )
    .fetch_optional(conn)
    .await
}

/// Invoice berlaku pesanan yang dikunci untuk pembatalan pesanan (US-1920).
pub(super) struct LockedCurrentInvoice {
    pub(super) id: Uuid,
    pub(super) status: String,
    pub(super) version: i32,
}

/// Mengunci (`FOR UPDATE`) proyeksi invoice berlaku pesanan `order_id` milik `client_id`: ujung rantai pengganti, sama
/// dengan [`current_invoice`]. Bila Keuangan sedang membatalkan invoice ini dan menerbitkan pengganti, kunci menunggu
/// lalu membaca status terbaru (Dibatalkan), sehingga pemanggil menolak tanpa efek (US-1920 AC6).
pub(super) async fn lock_current_invoice(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Option<LockedCurrentInvoice>, sqlx::Error> {
    sqlx::query_as!(
        LockedCurrentInvoice,
        "SELECT i.id, s.status, s.version \
         FROM app.b2b_invoice i \
         JOIN app.b2b_invoice_state s ON s.b2b_invoice_id = i.id AND s.corporate_client_id = i.corporate_client_id \
         WHERE i.corporate_order_id = $1 AND i.corporate_client_id = $2 \
           AND NOT EXISTS (SELECT 1 FROM app.b2b_invoice r WHERE r.replaces_invoice_id = i.id) \
         ORDER BY i.issued_at DESC, i.id DESC \
         LIMIT 1 \
         FOR UPDATE OF s",
        order_id,
        client_id,
    )
    .fetch_optional(conn)
    .await
}

/// Invoice berlaku pesanan untuk HR: ujung rantai pengganti (invoice yang belum digantikan).
pub(super) struct CurrentInvoiceRow {
    pub(super) id: Uuid,
    pub(super) invoice_number: String,
    pub(super) status: String,
    pub(super) issue_date: Date,
    pub(super) due_date: Date,
    pub(super) total_idr: i64,
}

/// Invoice berlaku pesanan `order_id` milik perusahaan `client_id` (selain itu `None`).
pub(super) async fn current_invoice(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Option<CurrentInvoiceRow>, sqlx::Error> {
    sqlx::query_as!(
        CurrentInvoiceRow,
        "SELECT i.id, i.invoice_number, s.status, i.issue_date, i.due_date, i.total_idr \
         FROM app.b2b_invoice i \
         JOIN app.b2b_invoice_state s ON s.b2b_invoice_id = i.id AND s.corporate_client_id = i.corporate_client_id \
         WHERE i.corporate_order_id = $1 AND i.corporate_client_id = $2 \
           AND NOT EXISTS (SELECT 1 FROM app.b2b_invoice r WHERE r.replaces_invoice_id = i.id) \
         ORDER BY i.issued_at DESC, i.id DESC \
         LIMIT 1",
        order_id,
        client_id,
    )
    .fetch_optional(pool)
    .await
}

/// Satu baris daftar invoice (HR dan backoffice, CR-047 Paket 5b): uraian baris pertama sebagai nama paket, nomor invoice
/// yang digantikan bila pengganti. Tanpa NPWP, alamat, rekening, dan peserta.
pub(super) struct InvoiceListRow {
    pub(super) id: Uuid,
    pub(super) invoice_number: String,
    pub(super) corporate_client_id: Uuid,
    pub(super) company_legal_name: String,
    pub(super) corporate_order_id: Uuid,
    pub(super) service_name: String,
    pub(super) issued_at: OffsetDateTime,
    pub(super) issue_date: Date,
    pub(super) due_date: Date,
    pub(super) total_idr: i64,
    pub(super) status: String,
    pub(super) replaces_invoice_number: Option<String>,
}

/// Invoice perusahaan `client_id`, terbaru dulu, sesudah kursor `(after_issued_at, after_id)` bila ada (HR; filter
/// tenant di query, ADR-028 butir 1).
///
/// Invoice tanpa baris tetap tercantum (TD-800, pola KEPUTUSAN-1880): baris ke-1 di-LEFT JOIN karena skema tidak
/// menjamin invoice punya baris, dan nama layanan jatuh ke `service_name` harga terkunci pesanannya. Harga terkunci selalu
/// ada (FK `fk_b2b_invoice_corporate_order_id_price_lock`), jadi JOIN biasa ke sana tidak membuang invoice apa pun.
pub(super) async fn list_for_client(
    pool: &PgPool,
    client_id: Uuid,
    after_issued_at: Option<OffsetDateTime>,
    after_id: Option<Uuid>,
    limit: i64,
) -> Result<Vec<InvoiceListRow>, sqlx::Error> {
    sqlx::query_as!(
        InvoiceListRow,
        r#"SELECT i.id, i.invoice_number, i.corporate_client_id, i.company_legal_name, i.corporate_order_id,
                  COALESCE(l.description, pl.service_name) AS "service_name!", i.issued_at, i.issue_date, i.due_date,
                  i.total_idr, s.status, r.invoice_number AS "replaces_invoice_number?"
           FROM app.b2b_invoice i
           JOIN app.b2b_invoice_state s ON s.b2b_invoice_id = i.id AND s.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_order_price_lock pl ON pl.corporate_order_id = i.corporate_order_id
           LEFT JOIN app.b2b_invoice_line l ON l.b2b_invoice_id = i.id AND l.line_no = 1
           LEFT JOIN app.b2b_invoice r ON r.id = i.replaces_invoice_id AND r.corporate_client_id = i.corporate_client_id
           WHERE i.corporate_client_id = $1
             AND ($2::timestamptz IS NULL OR $3::uuid IS NULL OR (i.issued_at, i.id) < ($2, $3))
           ORDER BY i.issued_at DESC, i.id DESC
           LIMIT $4"#,
        client_id,
        after_issued_at,
        after_id,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Semua invoice lintas perusahaan untuk Keuangan (backoffice), terbaru dulu, berhalaman kursor. `status` (CR-055)
/// menyaring menurut status yang **dilihat** pengguna: Terbit yang jatuh temponya sebelum `today` (tanggal WIB) dibaca
/// `overdue`, sama dengan [`super::domain::effective_status`] (KEPUTUSAN-1371); `None` = semua status. Invoice tanpa
/// baris tetap tercantum seperti [`list_for_client`] (TD-800).
pub(super) async fn list_all(
    pool: &PgPool,
    after_issued_at: Option<OffsetDateTime>,
    after_id: Option<Uuid>,
    limit: i64,
    status: Option<&str>,
    today: Date,
) -> Result<Vec<InvoiceListRow>, sqlx::Error> {
    sqlx::query_as!(
        InvoiceListRow,
        r#"SELECT i.id, i.invoice_number, i.corporate_client_id, i.company_legal_name, i.corporate_order_id,
                  COALESCE(l.description, pl.service_name) AS "service_name!", i.issued_at, i.issue_date, i.due_date,
                  i.total_idr, s.status, r.invoice_number AS "replaces_invoice_number?"
           FROM app.b2b_invoice i
           JOIN app.b2b_invoice_state s ON s.b2b_invoice_id = i.id AND s.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_order_price_lock pl ON pl.corporate_order_id = i.corporate_order_id
           LEFT JOIN app.b2b_invoice_line l ON l.b2b_invoice_id = i.id AND l.line_no = 1
           LEFT JOIN app.b2b_invoice r ON r.id = i.replaces_invoice_id AND r.corporate_client_id = i.corporate_client_id
           WHERE ($1::timestamptz IS NULL OR $2::uuid IS NULL OR (i.issued_at, i.id) < ($1, $2))
             AND ($4::text IS NULL
                  OR (CASE WHEN s.status = 'issued' AND i.due_date < $5 THEN 'overdue' ELSE s.status END) = $4)
           ORDER BY i.issued_at DESC, i.id DESC
           LIMIT $3"#,
        after_issued_at,
        after_id,
        limit,
        status,
        today,
    )
    .fetch_all(pool)
    .await
}

/// Ringkasan invoice lewat jatuh tempo lintas perusahaan (Beranda staf, CR-055).
pub(super) struct OverdueTotalsRow {
    pub(super) count: i64,
    pub(super) total_idr: i64,
}

/// Aturan KEPUTUSAN-1561 (sama dengan Beranda HR dan `effective_status`): status tersimpan Terbit atau Lewat jatuh
/// tempo, dan lewat bila tersimpan Lewat jatuh tempo atau `due_date < today` (tanggal WIB). Jatuh tempo hari ini
/// belum lewat. Total tidak dikurangi alokasi pelunasan sebagian (KEPUTUSAN-1561, TD-571).
pub(super) async fn overdue_totals(
    pool: &PgPool,
    today: Date,
) -> Result<OverdueTotalsRow, sqlx::Error> {
    sqlx::query_as!(
        OverdueTotalsRow,
        r#"SELECT count(*)::bigint AS "count!", COALESCE(sum(i.total_idr), 0)::bigint AS "total_idr!"
           FROM app.b2b_invoice i
           JOIN app.b2b_invoice_state s ON s.b2b_invoice_id = i.id AND s.corporate_client_id = i.corporate_client_id
           WHERE s.status IN ('issued', 'overdue') AND (s.status = 'overdue' OR i.due_date < $1)"#,
        today,
    )
    .fetch_one(pool)
    .await
}

/// Satu invoice lewat jatuh tempo di kartu Beranda staf. Nama perusahaan = salinan saat terbit (sama dengan daftar
/// Keuangan); tanpa NPWP, alamat, rekening, dan peserta.
pub(super) struct OverdueInvoiceRow {
    pub(super) id: Uuid,
    pub(super) invoice_number: String,
    pub(super) company_legal_name: String,
    pub(super) due_date: Date,
    pub(super) total_idr: i64,
}

/// Invoice lewat jatuh tempo, paling lama lewat dulu (jatuh tempo, lalu terbit, lalu ID), paling banyak `limit`.
pub(super) async fn overdue_invoices(
    pool: &PgPool,
    today: Date,
    limit: i64,
) -> Result<Vec<OverdueInvoiceRow>, sqlx::Error> {
    sqlx::query_as!(
        OverdueInvoiceRow,
        r#"SELECT i.id, i.invoice_number, i.company_legal_name, i.due_date, i.total_idr
           FROM app.b2b_invoice i
           JOIN app.b2b_invoice_state s ON s.b2b_invoice_id = i.id AND s.corporate_client_id = i.corporate_client_id
           WHERE s.status IN ('issued', 'overdue') AND (s.status = 'overdue' OR i.due_date < $1)
           ORDER BY i.due_date, i.issued_at, i.id
           LIMIT $2"#,
        today,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Perusahaan pemilik invoice `id` (tanpa filter tenant; hanya untuk `authz::corporate_object`).
pub(super) async fn invoice_owner(pool: &PgPool, id: Uuid) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT corporate_client_id FROM app.b2b_invoice WHERE id = $1",
        id
    )
    .fetch_optional(pool)
    .await
}

/// ID dan perusahaan pemilik invoice bernomor `number` (tanpa filter tenant; hanya untuk `authz::corporate_object`).
pub(super) async fn invoice_owner_by_number(
    pool: &PgPool,
    number: &str,
) -> Result<Option<(Uuid, Uuid)>, sqlx::Error> {
    let row = sqlx::query!(
        "SELECT id, corporate_client_id FROM app.b2b_invoice WHERE invoice_number = $1",
        number
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| (r.id, r.corporate_client_id)))
}

/// Header invoice lengkap untuk HR perusahaannya (US-1909 AC1): salinan data perusahaan dan rekening tujuan saat terbit,
/// nominal, status tersimpan, serta rujukan invoice yang digantikan dan penggantinya.
pub(super) struct InvoiceDetailRow {
    pub(super) id: Uuid,
    pub(super) invoice_number: String,
    pub(super) corporate_order_id: Uuid,
    pub(super) replaces_invoice_id: Option<Uuid>,
    pub(super) replaces_invoice_number: Option<String>,
    pub(super) replaced_by_invoice_id: Option<Uuid>,
    pub(super) replaced_by_invoice_number: Option<String>,
    pub(super) issued_at: OffsetDateTime,
    pub(super) issue_date: Date,
    pub(super) payment_term_days: i32,
    pub(super) due_date: Date,
    pub(super) company_legal_name: String,
    pub(super) company_npwp: String,
    pub(super) company_office_address: String,
    pub(super) subtotal_idr: i64,
    pub(super) tax_treatment: String,
    pub(super) tax_rate_bp: i32,
    pub(super) tax_idr: i64,
    pub(super) total_idr: i64,
    pub(super) status: String,
    /// Salinan penerbit (invoice kanal payment gateway, US-1909 AC1); `None` untuk invoice lama ber-rekening.
    pub(super) issuer_legal_name: Option<String>,
    pub(super) issuer_address: Option<String>,
    pub(super) issuer_npwp: Option<String>,
    /// Rincian harga terkunci per pihak (AB-81, pengecualian korporat AB-13; tabel T yang tidak berubah).
    pub(super) partner_unit_price_idr: i64,
    pub(super) unit_margin_idr: i64,
    pub(super) billed_participants: i32,
    pub(super) partner_tax_idr: i64,
    pub(super) platform_tax_idr: i64,
    /// Kunci pajak per pihak (sejak CR-057 Paket 1B); `None` untuk pesanan sebelum kunci pajak ada.
    pub(super) partner_tax_applies: Option<bool>,
    pub(super) platform_tax_applies: Option<bool>,
}

/// Invoice `id` milik perusahaan `client_id` (selain itu `None`).
pub(super) async fn find_invoice(
    pool: &PgPool,
    client_id: Uuid,
    id: Uuid,
) -> Result<Option<InvoiceDetailRow>, sqlx::Error> {
    sqlx::query_as!(
        InvoiceDetailRow,
        r#"SELECT i.id, i.invoice_number, i.corporate_order_id, i.replaces_invoice_id,
                  r.invoice_number AS "replaces_invoice_number?", n.id AS "replaced_by_invoice_id?",
                  n.invoice_number AS "replaced_by_invoice_number?", i.issued_at, i.issue_date, i.payment_term_days,
                  i.due_date, i.company_legal_name, i.company_npwp, i.company_office_address, i.subtotal_idr,
                  i.tax_treatment, i.tax_rate_bp, i.tax_idr, i.total_idr, s.status,
                  iss.issuer_legal_name AS "issuer_legal_name?", iss.issuer_address AS "issuer_address?",
                  iss.issuer_npwp AS "issuer_npwp?", l.partner_unit_price_idr, l.unit_margin_idr,
                  l.billed_participants, l.partner_tax_idr, l.platform_tax_idr,
                  (t.partner_is_pkp AND t.partner_tax_treatment = 'taxable') AS "partner_tax_applies?",
                  (t.platform_is_pkp AND t.platform_tax_treatment = 'taxable') AS "platform_tax_applies?"
           FROM app.b2b_invoice i
           JOIN app.b2b_invoice_state s ON s.b2b_invoice_id = i.id AND s.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_order_price_lock l ON l.corporate_order_id = i.corporate_order_id
           LEFT JOIN app.corporate_order_tax_lock t ON t.corporate_order_id = i.corporate_order_id
           LEFT JOIN app.b2b_invoice_issuer iss
             ON iss.b2b_invoice_id = i.id AND iss.corporate_client_id = i.corporate_client_id
           LEFT JOIN app.b2b_invoice r ON r.id = i.replaces_invoice_id AND r.corporate_client_id = i.corporate_client_id
           LEFT JOIN app.b2b_invoice n ON n.replaces_invoice_id = i.id AND n.corporate_client_id = i.corporate_client_id
           WHERE i.id = $1 AND i.corporate_client_id = $2"#,
        id,
        client_id,
    )
    .fetch_optional(pool)
    .await
}

/// Satu baris invoice (tanpa peserta, AB-87).
pub(super) struct InvoiceLineRow {
    pub(super) line_no: i32,
    pub(super) description: String,
    pub(super) quantity: i32,
    pub(super) unit_price_idr: i64,
    pub(super) amount_idr: i64,
}

/// Baris ke-1 invoice `id` milik perusahaan `client_id` yang disusun ulang dari harga terkunci pesanannya, persis seperti
/// [`insert_line`] menulisnya saat terbit (uraian = nama paket, jumlah = peserta ditagih, harga per peserta, jumlah =
/// subtotal). Hanya untuk invoice yang tidak punya baris tersimpan (TD-800); `None` bila invoice tidak ada atau milik
/// perusahaan lain.
pub(super) async fn line_from_price_lock(
    pool: &PgPool,
    client_id: Uuid,
    id: Uuid,
) -> Result<Option<InvoiceLineRow>, sqlx::Error> {
    sqlx::query_as!(
        InvoiceLineRow,
        r#"SELECT 1::integer AS "line_no!", pl.service_name AS description, pl.billed_participants AS quantity,
                  pl.unit_price_idr, pl.subtotal_idr AS amount_idr
           FROM app.b2b_invoice i
           JOIN app.corporate_order_price_lock pl ON pl.corporate_order_id = i.corporate_order_id
           WHERE i.id = $1 AND i.corporate_client_id = $2"#,
        id,
        client_id,
    )
    .fetch_optional(pool)
    .await
}

/// Baris invoice `id` milik perusahaan `client_id`, urut nomor baris.
pub(super) async fn invoice_lines(
    pool: &PgPool,
    client_id: Uuid,
    id: Uuid,
) -> Result<Vec<InvoiceLineRow>, sqlx::Error> {
    sqlx::query_as!(
        InvoiceLineRow,
        "SELECT l.line_no, l.description, l.quantity, l.unit_price_idr, l.amount_idr \
         FROM app.b2b_invoice_line l JOIN app.b2b_invoice i ON i.id = l.b2b_invoice_id \
         WHERE l.b2b_invoice_id = $1 AND i.corporate_client_id = $2 \
         ORDER BY l.line_no",
        id,
        client_id,
    )
    .fetch_all(pool)
    .await
}

/// Apakah perusahaan `client_id` sudah dihapus lunak, di transaksi pemanggil; baris dikunci `FOR SHARE` sampai
/// transaksi selesai, sehingga penghapusan bersamaan menunggu (TD-443). `None` = baris tidak ada.
pub(super) async fn company_deleted(
    conn: &mut PgConnection,
    client_id: Uuid,
) -> Result<Option<bool>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT (deleted_at IS NOT NULL) AS "deleted!" FROM app.corporate_client WHERE id = $1 FOR SHARE"#,
        client_id,
    )
    .fetch_optional(conn)
    .await
}

/// Pelaku transisi status invoice (STD-R `actor_type`/`actor_account_id`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum InvoiceActor {
    /// HR perusahaan (akun realm `korporat`).
    CorporateAdmin(Uuid),
    /// HR perusahaan yang membatalkan pesanannya sebelum dibayar (US-1920, KEPUTUSAN-1434); hanya dibentuk
    /// `billing::order_cancel`. Disimpan sebagai `corporate_admin`.
    CorporateAdminCancellingOrder(Uuid),
    /// Admin Ruang Sehat (Keuangan).
    RsAdmin(Uuid),
    /// Proses sistem: pelunasan otomatis dari payment gateway (US-1922 AC1, ADR-036 butir 7). Hanya ke Lunas.
    System,
}

impl InvoiceActor {
    /// Jenis pelaku untuk tabel pelaku per transisi.
    pub(in crate::modules::corporate) fn kind(self) -> InvoiceActorKind {
        match self {
            Self::CorporateAdmin(_) => InvoiceActorKind::CorporateAdmin,
            Self::CorporateAdminCancellingOrder(_) => {
                InvoiceActorKind::CorporateAdminCancellingOrder
            }
            Self::RsAdmin(_) => InvoiceActorKind::RsAdmin,
            Self::System => InvoiceActorKind::System,
        }
    }

    /// ID akun pelaku; `None` untuk proses sistem.
    pub(in crate::modules::corporate) fn account_id(self) -> Option<Uuid> {
        match self {
            Self::CorporateAdmin(a) | Self::CorporateAdminCancellingOrder(a) | Self::RsAdmin(a) => {
                Some(a)
            }
            Self::System => None,
        }
    }

    fn columns(self) -> (&'static str, Option<Uuid>) {
        match self {
            Self::CorporateAdmin(a) | Self::CorporateAdminCancellingOrder(a) => {
                ("corporate_admin", Some(a))
            }
            Self::RsAdmin(a) => ("rs_admin", Some(a)),
            Self::System => ("system", None),
        }
    }
}

/// Penyimpanan riwayat dan proyeksi status satu invoice di transaksi pemanggil (ADR-008 butir 2-3).
pub(super) struct InvoiceStatusStore<'c> {
    pub(super) conn: &'c mut PgConnection,
    pub(super) invoice_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) event_id: Uuid,
    pub(super) actor: InvoiceActor,
    pub(super) reason_code: Option<&'static str>,
    pub(super) correlation_id: CorrelationId,
}

impl StatusStore<InvoiceStatus> for InvoiceStatusStore<'_> {
    type Error = InvoiceRepoError;

    async fn current(&mut self) -> Result<Option<Current<InvoiceStatus>>, InvoiceRepoError> {
        let row = sqlx::query!(
            r#"SELECT s.status AS "status?", s.version AS "version?"
               FROM app.b2b_invoice i
               LEFT JOIN app.b2b_invoice_state s
                 ON s.b2b_invoice_id = i.id AND s.corporate_client_id = i.corporate_client_id
               WHERE i.id = $1 AND i.corporate_client_id = $2"#,
            self.invoice_id,
            self.corporate_client_id,
        )
        .fetch_optional(&mut *self.conn)
        .await
        .map_err(map_db)?
        .ok_or(InvoiceRepoError::NotFound)?;
        match (row.status, row.version) {
            (None, None) => Ok(None),
            (Some(status), Some(version)) => Ok(Some(Current {
                status: InvoiceStatus::parse(&status).ok_or(InvoiceRepoError::Corrupt)?,
                version,
            })),
            _ => Err(InvoiceRepoError::Corrupt),
        }
    }

    async fn append(&mut self, step: Step<InvoiceStatus>) -> Result<Appended, InvoiceRepoError> {
        let (actor_type, actor_account_id) = self.actor.columns();
        let n = sqlx::query!(
            "INSERT INTO app.b2b_invoice_status_event \
                 (id, b2b_invoice_id, version, from_status, to_status, reason_code, actor_type, actor_account_id, \
                  correlation_id) \
             SELECT $1, i.id, $3, $4, $5, $6, $7, $8, $9 FROM app.b2b_invoice i \
             WHERE i.id = $2 AND i.corporate_client_id = $10 \
             ON CONFLICT ON CONSTRAINT uq_b2b_inv_status_event_b2b_invoice_id_version DO NOTHING",
            self.event_id,
            self.invoice_id,
            step.version,
            step.from.map(InvoiceStatus::as_str),
            step.to.as_str(),
            self.reason_code,
            actor_type,
            actor_account_id,
            self.correlation_id.as_uuid(),
            self.corporate_client_id,
        )
        .execute(&mut *self.conn)
        .await
        .map_err(map_db)?
        .rows_affected();
        Ok(if n == 1 {
            Appended::Inserted
        } else {
            Appended::Lost
        })
    }

    async fn project(&mut self, step: Step<InvoiceStatus>) -> Result<bool, InvoiceRepoError> {
        let n = if step.version == 1 {
            sqlx::query!(
                "INSERT INTO app.b2b_invoice_state (b2b_invoice_id, status, version, corporate_client_id) \
                 VALUES ($1, $2, 1, $3)",
                self.invoice_id,
                step.to.as_str(),
                self.corporate_client_id,
            )
            .execute(&mut *self.conn)
            .await
        } else {
            sqlx::query!(
                "UPDATE app.b2b_invoice_state SET status = $3, version = $4, updated_at = now() \
                 WHERE b2b_invoice_id = $1 AND corporate_client_id = $2 AND version = $4 - 1",
                self.invoice_id,
                self.corporate_client_id,
                step.to.as_str(),
                step.version,
            )
            .execute(&mut *self.conn)
            .await
        }
        .map_err(map_db)?
        .rows_affected();
        Ok(n == 1)
    }
}
