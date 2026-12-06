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

/// Invoice baru (header). Nominal dari [`LockAmounts`]; rekening dari konfigurasi.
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
    pub(super) bank_name: &'a str,
    pub(super) bank_account_holder: &'a str,
    pub(super) bank_account_number: &'a str,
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
              bank_name, bank_account_holder, bank_account_number, subtotal_idr, tax_treatment, tax_rate_bp, tax_idr, \
              total_idr) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21)",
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
        i.bank_name,
        i.bank_account_holder,
        i.bank_account_number,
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

/// Pelaku transisi status invoice (STD-R `actor_type`/`actor_account_id`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum InvoiceActor {
    /// HR perusahaan (akun realm `korporat`).
    CorporateAdmin(Uuid),
    /// Admin Ruang Sehat (Keuangan).
    RsAdmin(Uuid),
}

impl InvoiceActor {
    /// Jenis pelaku untuk tabel pelaku per transisi.
    pub(in crate::modules::corporate) fn kind(self) -> InvoiceActorKind {
        match self {
            Self::CorporateAdmin(_) => InvoiceActorKind::CorporateAdmin,
            Self::RsAdmin(_) => InvoiceActorKind::RsAdmin,
        }
    }

    /// ID akun pelaku.
    pub(in crate::modules::corporate) fn account_id(self) -> Uuid {
        match self {
            Self::CorporateAdmin(a) | Self::RsAdmin(a) => a,
        }
    }

    fn columns(self) -> (&'static str, Uuid) {
        match self {
            Self::CorporateAdmin(a) => ("corporate_admin", a),
            Self::RsAdmin(a) => ("rs_admin", a),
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
