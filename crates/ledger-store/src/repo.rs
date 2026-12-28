//! Query tabel A13. `journal_entry` dan `journal_line` hanya `INSERT` (ADR-004); `journal_account` hanya dibaca.

use foundation::{Uuid, new_id};
use ledger::{EntryDraft, Line};
use sqlx::PgConnection;
use time::OffsetDateTime;

pub(crate) struct EntryRow {
    pub(crate) id: Uuid,
    pub(crate) entry_type: String,
    pub(crate) reverses_journal_entry_id: Option<Uuid>,
    pub(crate) occurred_at: OffsetDateTime,
    pub(crate) description: String,
    pub(crate) total_debit_idr: i64,
    pub(crate) patient_order_id: Option<Uuid>,
    pub(crate) payment_capture_id: Option<Uuid>,
    pub(crate) refund_id: Option<Uuid>,
    pub(crate) partner_obligation_id: Option<Uuid>,
}

pub(crate) struct LineRow {
    pub(crate) line_no: i16,
    pub(crate) journal_account_id: Uuid,
    pub(crate) side: String,
    pub(crate) amount_idr: i64,
}

pub(crate) async fn active_account(
    conn: &mut PgConnection,
    purpose: &str,
    partner_id: Option<Uuid>,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM app.journal_account \
         WHERE purpose_code = $1 AND partner_id IS NOT DISTINCT FROM $2 AND deleted_at IS NULL",
        purpose,
        partner_id,
    )
    .fetch_optional(&mut *conn)
    .await
}

/// Akun aktif di antara `ids`, dikunci `FOR SHARE` sampai transaksi selesai supaya hapus lunak tidak menyelip
/// di antara pemeriksaan dan commit (review DBA N3 (b)). Urut ID supaya urutan penguncian sama.
pub(crate) async fn lock_active_accounts(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM app.journal_account WHERE id = ANY($1) AND deleted_at IS NULL \
         ORDER BY id FOR SHARE",
        ids,
    )
    .fetch_all(&mut *conn)
    .await
}

/// `false` bila kalah di constraint unik mana pun (kunci idempotensi atau satu pembalik per jurnal). Tanpa target
/// konflik supaya keduanya ditangani; PostgreSQL menunggu transaksi pesaing selesai lebih dulu.
pub(crate) async fn insert_entry(
    conn: &mut PgConnection,
    id: Uuid,
    created_by: Option<Uuid>,
    draft: &EntryDraft,
) -> Result<bool, sqlx::Error> {
    let refs = draft.references();
    let r = sqlx::query!(
        "INSERT INTO app.journal_entry (id, created_by, entry_type, reverses_journal_entry_id, occurred_at, \
         description, total_debit_idr, total_credit_idr, idempotency_key, patient_order_id, payment_capture_id, \
         refund_id, partner_obligation_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $7, $8, $9, $10, $11, $12) ON CONFLICT DO NOTHING",
        id,
        created_by,
        draft.kind().entry_type_str(),
        draft.kind().reverses(),
        draft.occurred_at(),
        draft.description(),
        draft.total().get(),
        draft.idempotency_key().as_str(),
        refs.patient_order_id,
        refs.payment_capture_id,
        refs.refund_id,
        refs.partner_obligation_id,
    )
    .execute(&mut *conn)
    .await?;
    Ok(r.rows_affected() == 1)
}

pub(crate) async fn insert_line(
    conn: &mut PgConnection,
    entry_id: Uuid,
    created_by: Option<Uuid>,
    occurred_at: OffsetDateTime,
    line: &Line,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.journal_line (id, created_by, journal_entry_id, line_no, journal_account_id, side, \
         amount_idr, occurred_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        new_id(),
        created_by,
        entry_id,
        line.line_no,
        line.account_id,
        line.side.as_str(),
        line.amount.get(),
        occurred_at,
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub(crate) async fn entry_by_key(
    conn: &mut PgConnection,
    key: &str,
) -> Result<Option<EntryRow>, sqlx::Error> {
    sqlx::query_as!(
        EntryRow,
        "SELECT id, entry_type, reverses_journal_entry_id, occurred_at, description, total_debit_idr, \
         patient_order_id, payment_capture_id, refund_id, partner_obligation_id \
         FROM app.journal_entry WHERE idempotency_key = $1",
        key,
    )
    .fetch_optional(&mut *conn)
    .await
}

pub(crate) async fn entry_by_id(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<EntryRow>, sqlx::Error> {
    sqlx::query_as!(
        EntryRow,
        "SELECT id, entry_type, reverses_journal_entry_id, occurred_at, description, total_debit_idr, \
         patient_order_id, payment_capture_id, refund_id, partner_obligation_id \
         FROM app.journal_entry WHERE id = $1",
        id,
    )
    .fetch_optional(&mut *conn)
    .await
}

pub(crate) async fn lines(
    conn: &mut PgConnection,
    entry_id: Uuid,
) -> Result<Vec<LineRow>, sqlx::Error> {
    sqlx::query_as!(
        LineRow,
        "SELECT line_no, journal_account_id, side, amount_idr FROM app.journal_line \
         WHERE journal_entry_id = $1 ORDER BY line_no",
        entry_id,
    )
    .fetch_all(&mut *conn)
    .await
}
