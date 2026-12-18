//! Query tabel `b2b_payment_*` dan `b2b_fund_split_instruction_line` (CR-057 Paket 3). Tabel T dan R hanya `INSERT`
//! (ADR-004); proyeksi status percobaan maju lewat `status_flow` ([`AttemptStatusStore`]).

use super::gateway_payment_domain::AttemptStatus;
use foundation::{CorrelationId, Uuid};
use sqlx::{PgConnection, PgPool};
use status_flow::{Appended, Current, StatusStore, Step};
use time::{Date, OffsetDateTime};

/// Nama constraint yang dipetakan ke kode respons.
pub(super) const ATTEMPT_ACTIVE_UNIQUE: &str = "uqp_b2b_pay_attempt_state_active";
pub(super) const ATTEMPT_KEY_UNIQUE: &str = "uq_b2b_pay_attempt_idempotency_key";
pub(super) const ATTEMPT_REF_UNIQUE: &str = "uq_b2b_pay_attempt_gateway_order_ref";
pub(super) const ATTEMPT_INVOICE_OPEN: &str = "ck_b2b_pay_attempt_invoice_open";
pub(super) const ATTEMPT_BEFORE_DUE: &str = "ck_b2b_pay_attempt_before_due";
pub(super) const SPLIT_ACTIVE_ACCOUNT: &str = "ck_b2b_split_line_active_account";
pub(super) const RECEIPT_ATTEMPT_UNIQUE: &str = "uq_b2b_pay_receipt_b2b_payment_attempt_id";
pub(super) const CAPTURE_INVOICE_UNIQUE: &str = "uq_b2b_pay_capture_invoice";
pub(super) const ATTEMPT_NO_ALLOCATIONS: &str = "ck_b2b_pay_attempt_no_allocations";

/// Invoice yang hendak dibayar beserta pesanan dan harga terkuncinya.
pub(super) struct PayableInvoice {
    pub(super) id: Uuid,
    pub(super) corporate_order_id: Uuid,
    pub(super) total_idr: i64,
    pub(super) due_date: Date,
    pub(super) status: String,
    pub(super) version: i32,
    pub(super) order_status: String,
    pub(super) partner_id: Uuid,
    /// Harga klinik × jumlah ditagih (harga terkunci, AB-81; ADR-036 butir 1).
    pub(super) partner_subtotal_idr: i64,
    /// PPN bagian klinik (harga terkunci, KEPUTUSAN-675/676, CR-057 P1B).
    pub(super) partner_tax_idr: i64,
    pub(super) company_deleted: bool,
    pub(super) replaced: bool,
    pub(super) captured: bool,
    /// Ada alokasi transfer manual hidup (US-1910: menunggu, Berlaku, atau menunggu pembalik). Kanal gateway ditutup
    /// agar satu invoice tidak lunas dua kali (ADR-036 butir 11).
    pub(super) manual_allocation: bool,
}

/// Invoice `id` milik `client_id` (tanpa kunci).
pub(super) async fn payable_invoice(
    pool: &PgPool,
    client_id: Uuid,
    id: Uuid,
) -> Result<Option<PayableInvoice>, sqlx::Error> {
    sqlx::query_as!(
        PayableInvoice,
        r#"SELECT i.id, i.corporate_order_id, i.total_idr, i.due_date, s.status, s.version,
                  os.status AS order_status, pl.partner_id,
                  (pl.partner_unit_price_idr * pl.billed_participants) AS "partner_subtotal_idr!", pl.partner_tax_idr,
                  (c.deleted_at IS NOT NULL) AS "company_deleted!",
                  EXISTS (SELECT 1 FROM app.b2b_invoice r WHERE r.replaces_invoice_id = i.id) AS "replaced!",
                  EXISTS (SELECT 1 FROM app.b2b_payment_capture x WHERE x.b2b_invoice_id = i.id) AS "captured!",
                  EXISTS (SELECT 1 FROM app.b2b_payment_allocation_state a WHERE a.b2b_invoice_id = i.id
                            AND a.status IN ('pending_approval','effective','reversal_pending')) AS "manual_allocation!"
           FROM app.b2b_invoice i
           JOIN app.b2b_invoice_state s ON s.b2b_invoice_id = i.id AND s.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_order_state os
             ON os.corporate_order_id = i.corporate_order_id AND os.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_order_price_lock pl ON pl.corporate_order_id = i.corporate_order_id
           JOIN app.corporate_client c ON c.id = i.corporate_client_id
           WHERE i.id = $1 AND i.corporate_client_id = $2"#,
        id,
        client_id,
    )
    .fetch_optional(pool)
    .await
}

/// Sama dengan [`payable_invoice`] di transaksi pemanggil, dengan proyeksi invoice lalu proyeksi pesanan dikunci
/// `FOR UPDATE` (urutan kunci sama dengan pembatalan pesanan dan pelunasan: invoice dulu).
///
/// Kunci diambil di pernyataan tersendiri lalu fakta invoice dibaca di pernyataan berikutnya: pada READ COMMITTED,
/// `SELECT ... FOR UPDATE` yang menunggu hanya membaca ulang baris yang dikunci, sedangkan subkueri `EXISTS`
/// (tangkapan, pengganti, alokasi manual) tetap memakai snapshot sebelum menunggu. Pembacaan sesudah kunci melihat
/// tangkapan transaksi yang baru saja melunasi (dua notifikasi bersamaan untuk instruksi lama dan baru: yang kalah dinilai
/// `duplicate_after_capture`, bukan `after_cancellation`).
pub(super) async fn lock_payable_invoice(
    conn: &mut PgConnection,
    client_id: Uuid,
    id: Uuid,
) -> Result<Option<PayableInvoice>, sqlx::Error> {
    let locked = sqlx::query_scalar!(
        r#"SELECT s.b2b_invoice_id
           FROM app.b2b_invoice i
           JOIN app.b2b_invoice_state s ON s.b2b_invoice_id = i.id AND s.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_order_state os
             ON os.corporate_order_id = i.corporate_order_id AND os.corporate_client_id = i.corporate_client_id
           WHERE i.id = $1 AND i.corporate_client_id = $2
           FOR UPDATE OF s, os"#,
        id,
        client_id,
    )
    .fetch_optional(&mut *conn)
    .await?;
    if locked.is_none() {
        return Ok(None);
    }
    sqlx::query_as!(
        PayableInvoice,
        r#"SELECT i.id, i.corporate_order_id, i.total_idr, i.due_date, s.status, s.version,
                  os.status AS order_status, pl.partner_id,
                  (pl.partner_unit_price_idr * pl.billed_participants) AS "partner_subtotal_idr!", pl.partner_tax_idr,
                  (c.deleted_at IS NOT NULL) AS "company_deleted!",
                  EXISTS (SELECT 1 FROM app.b2b_invoice r WHERE r.replaces_invoice_id = i.id) AS "replaced!",
                  EXISTS (SELECT 1 FROM app.b2b_payment_capture x WHERE x.b2b_invoice_id = i.id) AS "captured!",
                  EXISTS (SELECT 1 FROM app.b2b_payment_allocation_state a WHERE a.b2b_invoice_id = i.id
                            AND a.status IN ('pending_approval','effective','reversal_pending')) AS "manual_allocation!"
           FROM app.b2b_invoice i
           JOIN app.b2b_invoice_state s ON s.b2b_invoice_id = i.id AND s.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_order_state os
             ON os.corporate_order_id = i.corporate_order_id AND os.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_order_price_lock pl ON pl.corporate_order_id = i.corporate_order_id
           JOIN app.corporate_client c ON c.id = i.corporate_client_id
           WHERE i.id = $1 AND i.corporate_client_id = $2"#,
        id,
        client_id,
    )
    .fetch_optional(conn)
    .await
}

/// Satu percobaan beserta status terkini dan instruksi split-nya.
pub(super) struct AttemptRow {
    pub(super) id: Uuid,
    pub(super) b2b_invoice_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) idempotency_key: Uuid,
    pub(super) gateway_order_ref: String,
    pub(super) method_code: String,
    pub(super) payment_method_fee_id: Uuid,
    pub(super) invoice_amount_idr: i64,
    pub(super) fee_idr: i64,
    pub(super) amount_idr: i64,
    pub(super) due_minutes: i32,
    pub(super) expires_at: OffsetDateTime,
    pub(super) created_at: OffsetDateTime,
    pub(super) status: String,
    pub(super) settlement_ref: String,
    pub(super) clinic_share_idr: i64,
}

/// Percobaan dengan kunci idempotensi `key` (semua perusahaan; pemanggil memeriksa tenant).
pub(super) async fn attempt_by_key(
    exec: impl sqlx::PgExecutor<'_>,
    key: Uuid,
) -> Result<Option<AttemptRow>, sqlx::Error> {
    sqlx::query_as!(
        AttemptRow,
        r#"SELECT a.id, a.b2b_invoice_id, a.corporate_client_id, a.idempotency_key, a.gateway_order_ref, a.method_code,
                  a.payment_method_fee_id, a.invoice_amount_idr, a.fee_idr, a.amount_idr, a.due_minutes, a.expires_at,
                  a.created_at, s.status, l.bank_account_settlement_id AS settlement_ref,
                  l.value_idr AS clinic_share_idr
           FROM app.b2b_payment_attempt a
           JOIN app.b2b_payment_attempt_state s ON s.b2b_payment_attempt_id = a.id
           JOIN app.b2b_fund_split_instruction_line l ON l.b2b_payment_attempt_id = a.id
           WHERE a.idempotency_key = $1"#,
        key,
    )
    .fetch_optional(exec)
    .await
}

/// Invoice punya instruksi pembayaran aktif yang belum lewat masa berlaku (jam database; sama dengan penjaga
/// `ck_b2b_inv_state_cancel_attempt`). Dipanggil setelah proyeksi invoice dikunci.
pub(in crate::modules::corporate) async fn live_attempt_exists(
    conn: &mut PgConnection,
    invoice_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM app.b2b_payment_attempt_state s
             JOIN app.b2b_payment_attempt a ON a.id = s.b2b_payment_attempt_id
             WHERE s.b2b_invoice_id = $1 AND s.status IN ('created','instruction_issued')
               AND a.expires_at > statement_timestamp()) AS "e!""#,
        invoice_id,
    )
    .fetch_one(conn)
    .await
}

/// Percobaan aktif (created, instruction_issued) invoice `invoice_id` di transaksi pemanggil.
pub(super) async fn open_attempt(
    conn: &mut PgConnection,
    invoice_id: Uuid,
) -> Result<Option<AttemptRow>, sqlx::Error> {
    sqlx::query_as!(
        AttemptRow,
        r#"SELECT a.id, a.b2b_invoice_id, a.corporate_client_id, a.idempotency_key, a.gateway_order_ref, a.method_code,
                  a.payment_method_fee_id, a.invoice_amount_idr, a.fee_idr, a.amount_idr, a.due_minutes, a.expires_at,
                  a.created_at, s.status, l.bank_account_settlement_id AS settlement_ref,
                  l.value_idr AS clinic_share_idr
           FROM app.b2b_payment_attempt a
           JOIN app.b2b_payment_attempt_state s ON s.b2b_payment_attempt_id = a.id
           JOIN app.b2b_fund_split_instruction_line l ON l.b2b_payment_attempt_id = a.id
           WHERE s.b2b_invoice_id = $1 AND s.status IN ('created','instruction_issued')"#,
        invoice_id,
    )
    .fetch_optional(conn)
    .await
}

/// Percobaan yang ditampilkan untuk invoice `invoice_id` milik `client_id` (detail tagihan): percobaan yang melunasi bila
/// ada (dana ke instruksi lama yang diganti HR dapat melunasi sesudah instruksi pengganti terbit, owner 2026-12-18
/// jawaban B), selain itu percobaan terbaru.
pub(super) async fn latest_attempt(
    pool: &PgPool,
    client_id: Uuid,
    invoice_id: Uuid,
) -> Result<Option<AttemptRow>, sqlx::Error> {
    sqlx::query_as!(
        AttemptRow,
        r#"SELECT a.id, a.b2b_invoice_id, a.corporate_client_id, a.idempotency_key, a.gateway_order_ref, a.method_code,
                  a.payment_method_fee_id, a.invoice_amount_idr, a.fee_idr, a.amount_idr, a.due_minutes, a.expires_at,
                  a.created_at, s.status, l.bank_account_settlement_id AS settlement_ref,
                  l.value_idr AS clinic_share_idr
           FROM app.b2b_payment_attempt a
           JOIN app.b2b_payment_attempt_state s ON s.b2b_payment_attempt_id = a.id
           JOIN app.b2b_fund_split_instruction_line l ON l.b2b_payment_attempt_id = a.id
           WHERE a.b2b_invoice_id = $1 AND a.corporate_client_id = $2
           ORDER BY (s.status = 'captured') DESC, a.created_at DESC, a.id DESC
           LIMIT 1"#,
        invoice_id,
        client_id,
    )
    .fetch_optional(pool)
    .await
}

/// Percobaan menurut referensi `KP-` beserta nomor invoicenya (halaman bayar tiruan, KEPUTUSAN-1773). Semua perusahaan;
/// pemanggil memeriksa tenant lewat `authz::corporate_object`.
pub(super) struct AttemptWithInvoice {
    pub(super) row: AttemptRow,
    pub(super) invoice_number: String,
    pub(super) gateway_provider: String,
}

pub(super) async fn attempt_by_order_ref(
    pool: &PgPool,
    gateway_order_ref: &str,
) -> Result<Option<AttemptWithInvoice>, sqlx::Error> {
    let r = sqlx::query!(
        r#"SELECT a.id, a.b2b_invoice_id, a.corporate_client_id, a.idempotency_key, a.gateway_order_ref, a.method_code,
                  a.payment_method_fee_id, a.invoice_amount_idr, a.fee_idr, a.amount_idr, a.due_minutes, a.expires_at,
                  a.created_at, s.status, l.bank_account_settlement_id AS settlement_ref,
                  l.value_idr AS clinic_share_idr, i.invoice_number, a.gateway_provider
           FROM app.b2b_payment_attempt a
           JOIN app.b2b_payment_attempt_state s ON s.b2b_payment_attempt_id = a.id
           JOIN app.b2b_fund_split_instruction_line l ON l.b2b_payment_attempt_id = a.id
           JOIN app.b2b_invoice i ON i.id = a.b2b_invoice_id AND i.corporate_client_id = a.corporate_client_id
           WHERE a.gateway_order_ref = $1"#,
        gateway_order_ref,
    )
    .fetch_optional(pool)
    .await?;
    Ok(r.map(|r| AttemptWithInvoice {
        row: AttemptRow {
            id: r.id,
            b2b_invoice_id: r.b2b_invoice_id,
            corporate_client_id: r.corporate_client_id,
            idempotency_key: r.idempotency_key,
            gateway_order_ref: r.gateway_order_ref,
            method_code: r.method_code,
            payment_method_fee_id: r.payment_method_fee_id,
            invoice_amount_idr: r.invoice_amount_idr,
            fee_idr: r.fee_idr,
            amount_idr: r.amount_idr,
            due_minutes: r.due_minutes,
            expires_at: r.expires_at,
            created_at: r.created_at,
            status: r.status,
            settlement_ref: r.settlement_ref,
            clinic_share_idr: r.clinic_share_idr,
        },
        invoice_number: r.invoice_number,
        gateway_provider: r.gateway_provider,
    }))
}

/// Jam database (instan pembacaan tarif berlaku, pola Paket 1C `corporate_method_fees_at`).
pub(super) async fn db_now(conn: &mut PgConnection) -> Result<OffsetDateTime, sqlx::Error> {
    sqlx::query_scalar!(r#"SELECT now() AS "t!""#)
        .fetch_one(conn)
        .await
}

/// Tanggal WIB menurut jam database transaksi (bagian tanggal referensi `KP-`, sama dengan CHECK
/// `ck_b2b_pay_attempt_gateway_order_ref_date` yang memakai `created_at` bawaan `now()`).
pub(super) async fn db_date_wib(conn: &mut PgConnection) -> Result<Date, sqlx::Error> {
    sqlx::query_scalar!(r#"SELECT (now() AT TIME ZONE 'Asia/Jakarta')::date AS "d!""#)
        .fetch_one(conn)
        .await
}

/// Baris percobaan baru.
pub(super) struct NewAttempt<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) invoice_id: Uuid,
    pub(super) client_id: Uuid,
    pub(super) idempotency_key: Uuid,
    pub(super) provider: &'a str,
    pub(super) gateway_order_ref: &'a str,
    pub(super) method_code: &'a str,
    pub(super) fee_id: Uuid,
    pub(super) invoice_amount_idr: i64,
    pub(super) fee_idr: i64,
    pub(super) amount_idr: i64,
    pub(super) qris_mdr_idr: i64,
    pub(super) due_minutes: i32,
    pub(super) expires_at: OffsetDateTime,
}

pub(super) async fn insert_attempt(
    conn: &mut PgConnection,
    a: &NewAttempt<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.b2b_payment_attempt \
             (id, created_by, b2b_invoice_id, corporate_client_id, idempotency_key, gateway_provider, gateway_order_ref, \
              method_code, payment_method_fee_id, invoice_amount_idr, fee_idr, amount_idr, qris_mdr_idr, due_minutes, \
              expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
        a.id,
        a.created_by,
        a.invoice_id,
        a.client_id,
        a.idempotency_key,
        a.provider,
        a.gateway_order_ref,
        a.method_code,
        a.fee_id,
        a.invoice_amount_idr,
        a.fee_idr,
        a.amount_idr,
        a.qris_mdr_idr,
        a.due_minutes,
        a.expires_at,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Baris instruksi split (bagian klinik `FIX`).
pub(super) struct NewSplitLine<'a> {
    pub(super) attempt_id: Uuid,
    pub(super) attempt_amount_idr: i64,
    pub(super) partner_id: Uuid,
    pub(super) account_id: Uuid,
    pub(super) settlement_ref: &'a str,
    pub(super) value_idr: i64,
}

pub(super) async fn insert_split_line(
    conn: &mut PgConnection,
    l: &NewSplitLine<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.b2b_fund_split_instruction_line \
             (id, b2b_payment_attempt_id, attempt_amount_idr, partner_id, partner_bank_account_id, \
              bank_account_settlement_id, split_type, value_idr) \
         VALUES ($1, $2, $3, $4, $5, $6, 'FIX', $7)",
        foundation::new_id(),
        l.attempt_id,
        l.attempt_amount_idr,
        l.partner_id,
        l.account_id,
        l.settlement_ref,
        l.value_idr,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Referensi sesi DOKU; `false` bila percobaan ini sudah punya referensi (jawaban ulang).
pub(super) async fn insert_gateway_ref(
    conn: &mut PgConnection,
    attempt_id: Uuid,
    session_ref: &str,
    gateway_expires_at: Option<OffsetDateTime>,
) -> Result<bool, sqlx::Error> {
    let n = sqlx::query!(
        "INSERT INTO app.b2b_payment_attempt_gateway_ref (id, b2b_payment_attempt_id, gateway_session_ref, \
                                                          gateway_expires_at) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT ON CONSTRAINT uq_b2b_pay_attempt_ref_b2b_payment_attempt_id DO NOTHING",
        foundation::new_id(),
        attempt_id,
        session_ref,
        gateway_expires_at,
    )
    .execute(conn)
    .await?
    .rows_affected();
    Ok(n == 1)
}

/// Pelaku status percobaan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttemptActor {
    /// HR pemilik percobaan.
    CorporateAdmin(Uuid),
    /// Proses sistem (jawaban DOKU, pelunasan, kedaluwarsa).
    System,
}

impl AttemptActor {
    fn columns(self) -> (&'static str, Option<Uuid>) {
        match self {
            Self::CorporateAdmin(a) => ("corporate_admin", Some(a)),
            Self::System => ("system", None),
        }
    }
}

/// Galat penyimpanan status percobaan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttemptRepoError {
    NotFound,
    Corrupt,
    Database,
}

impl std::fmt::Display for AttemptRepoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotFound => "attempt_not_found",
            Self::Corrupt => "attempt_corrupt",
            Self::Database => "database",
        })
    }
}

/// Riwayat dan proyeksi status satu percobaan di transaksi pemanggil (ADR-008 butir 2-3).
pub(super) struct AttemptStatusStore<'c> {
    pub(super) conn: &'c mut PgConnection,
    pub(super) attempt_id: Uuid,
    pub(super) invoice_id: Uuid,
    pub(super) client_id: Uuid,
    pub(super) actor: AttemptActor,
    pub(super) reason_code: Option<&'static str>,
    pub(super) correlation_id: CorrelationId,
}

impl StatusStore<AttemptStatus> for AttemptStatusStore<'_> {
    type Error = AttemptRepoError;

    async fn current(&mut self) -> Result<Option<Current<AttemptStatus>>, AttemptRepoError> {
        let row = sqlx::query!(
            r#"SELECT s.status AS "status?", s.version AS "version?"
               FROM app.b2b_payment_attempt a
               LEFT JOIN app.b2b_payment_attempt_state s ON s.b2b_payment_attempt_id = a.id
               WHERE a.id = $1 AND a.b2b_invoice_id = $2 AND a.corporate_client_id = $3"#,
            self.attempt_id,
            self.invoice_id,
            self.client_id,
        )
        .fetch_optional(&mut *self.conn)
        .await
        .map_err(|_| AttemptRepoError::Database)?
        .ok_or(AttemptRepoError::NotFound)?;
        match (row.status, row.version) {
            (None, None) => Ok(None),
            (Some(status), Some(version)) => Ok(Some(Current {
                status: AttemptStatus::parse(&status).ok_or(AttemptRepoError::Corrupt)?,
                version,
            })),
            _ => Err(AttemptRepoError::Corrupt),
        }
    }

    async fn append(&mut self, step: Step<AttemptStatus>) -> Result<Appended, AttemptRepoError> {
        let (actor_type, actor_account_id) = self.actor.columns();
        let n = sqlx::query!(
            "INSERT INTO app.b2b_payment_attempt_status_event \
                 (id, b2b_payment_attempt_id, version, from_status, to_status, reason_code, actor_type, \
                  actor_account_id, correlation_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
             ON CONFLICT ON CONSTRAINT uq_b2b_pay_attempt_status_event_attempt_id_version DO NOTHING",
            foundation::new_id(),
            self.attempt_id,
            step.version,
            step.from.map(AttemptStatus::as_str),
            step.to.as_str(),
            self.reason_code,
            actor_type,
            actor_account_id,
            self.correlation_id.as_uuid(),
        )
        .execute(&mut *self.conn)
        .await
        .map_err(|_| AttemptRepoError::Database)?
        .rows_affected();
        Ok(if n == 1 {
            Appended::Inserted
        } else {
            Appended::Lost
        })
    }

    async fn project(&mut self, step: Step<AttemptStatus>) -> Result<bool, AttemptRepoError> {
        let n = if step.version == 1 {
            sqlx::query!(
                "INSERT INTO app.b2b_payment_attempt_state \
                     (b2b_payment_attempt_id, status, version, b2b_invoice_id, corporate_client_id) \
                 VALUES ($1, $2, 1, $3, $4)",
                self.attempt_id,
                step.to.as_str(),
                self.invoice_id,
                self.client_id,
            )
            .execute(&mut *self.conn)
            .await
        } else {
            sqlx::query!(
                "UPDATE app.b2b_payment_attempt_state SET status = $2, version = $3, updated_at = now() \
                 WHERE b2b_payment_attempt_id = $1 AND version = $3 - 1",
                self.attempt_id,
                step.to.as_str(),
                step.version,
            )
            .execute(&mut *self.conn)
            .await
        }
        .map_err(|_| AttemptRepoError::Database)?
        .rows_affected();
        Ok(n == 1)
    }
}

/// Percobaan untuk referensi DOKU `gateway_order_ref` (penerima kanal korporat). Proyeksi status dikunci
/// `FOR UPDATE` supaya notifikasi ganda untuk dana yang sama berurutan.
pub(super) struct AttemptForReceipt {
    pub(super) id: Uuid,
    pub(super) b2b_invoice_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) amount_idr: i64,
    pub(super) invoice_amount_idr: i64,
    pub(super) status: String,
}

pub(super) async fn attempt_by_ref(
    conn: &mut PgConnection,
    gateway_order_ref: &str,
) -> Result<Option<AttemptForReceipt>, sqlx::Error> {
    sqlx::query_as!(
        AttemptForReceipt,
        "SELECT a.id, a.b2b_invoice_id, a.corporate_client_id, a.amount_idr, a.invoice_amount_idr, s.status \
         FROM app.b2b_payment_attempt a \
         JOIN app.b2b_payment_attempt_state s ON s.b2b_payment_attempt_id = a.id \
         WHERE a.gateway_order_ref = $1",
        gateway_order_ref,
    )
    .fetch_optional(conn)
    .await
}

/// Penerimaan yang sudah tercatat untuk percobaan ini (notifikasi ulang untuk dana yang sama).
pub(super) async fn receipt_for_attempt(
    conn: &mut PgConnection,
    attempt_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM app.b2b_payment_receipt WHERE b2b_payment_attempt_id = $1",
        attempt_id,
    )
    .fetch_optional(conn)
    .await
}

/// Baris penerimaan baru.
pub(super) struct NewReceipt<'a> {
    pub(super) id: Uuid,
    pub(super) attempt_id: Uuid,
    pub(super) invoice_id: Uuid,
    pub(super) client_id: Uuid,
    /// `None` hanya bersama sumber `status_check` (US-1924 AC2; CHECK `ck_b2b_pay_receipt_source_notification`).
    pub(super) notification_id: Option<Uuid>,
    /// `notification` atau `status_check`.
    pub(super) confirmation_source: &'a str,
    pub(super) transaction_ref: Option<&'a str>,
    pub(super) amount_idr: i64,
    pub(super) confirmed_at: OffsetDateTime,
    pub(super) assessment: &'a str,
}

pub(super) async fn insert_receipt(
    conn: &mut PgConnection,
    r: &NewReceipt<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.b2b_payment_receipt \
             (id, b2b_payment_attempt_id, b2b_invoice_id, corporate_client_id, payment_gateway_notification_id, \
              confirmation_source, gateway_transaction_ref, amount_idr, status_check_confirmed_at, assessment) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        r.id,
        r.attempt_id,
        r.invoice_id,
        r.client_id,
        r.notification_id,
        r.confirmation_source,
        r.transaction_ref,
        r.amount_idr,
        r.confirmed_at,
        r.assessment,
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub(super) async fn insert_capture(
    conn: &mut PgConnection,
    receipt_id: Uuid,
    attempt_id: Uuid,
    invoice_id: Uuid,
    client_id: Uuid,
    invoice_amount_idr: i64,
) -> Result<Uuid, sqlx::Error> {
    let id = foundation::new_id();
    sqlx::query!(
        "INSERT INTO app.b2b_payment_capture \
             (id, b2b_payment_receipt_id, b2b_payment_attempt_id, b2b_invoice_id, corporate_client_id, \
              invoice_amount_idr) \
         VALUES ($1, $2, $3, $4, $5, $6)",
        id,
        receipt_id,
        attempt_id,
        invoice_id,
        client_id,
        invoice_amount_idr,
    )
    .execute(conn)
    .await?;
    Ok(id)
}
