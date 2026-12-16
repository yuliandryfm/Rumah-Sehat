//! Akses data catatan penyelesaian dan penutupan manual (US-1925). Tabel T: hanya `SELECT` dan `INSERT` untuk `rs_app`;
//! serialisasi keputusan lewat kunci proyeksi pesanan (penutupan) atau indeks unik keputusan (catatan).

use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// SQLSTATE dan constraint galat database (tanpa pesan; pesan dapat memuat isi baris, TD-03).
pub(super) fn constraint_of(e: &sqlx::Error) -> Option<String> {
    e.as_database_error()
        .and_then(|d| d.constraint())
        .map(str::to_owned)
}

/// Deadlock (`40P01`) atau kegagalan serialisasi (`40001`).
pub(super) fn is_lock_conflict(e: &sqlx::Error) -> bool {
    matches!(
        e.as_database_error().and_then(|d| d.code()).as_deref(),
        Some("40P01" | "40001")
    )
}

// ===== Rujukan invoice dan penerimaan =====

/// Invoice menurut nomornya.
pub(super) struct InvoiceRef {
    pub(super) id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) corporate_order_id: Uuid,
}

pub(super) async fn invoice_by_number(
    conn: &mut PgConnection,
    number: &str,
) -> Result<Option<InvoiceRef>, sqlx::Error> {
    sqlx::query_as!(
        InvoiceRef,
        "SELECT id, corporate_client_id, corporate_order_id FROM app.b2b_invoice WHERE invoice_number = $1",
        number,
    )
    .fetch_optional(conn)
    .await
}

/// Penerimaan dana payment gateway (antrean Keuangan, US-1922 AC4).
pub(super) struct ReceiptRef {
    pub(super) b2b_invoice_id: Uuid,
    pub(super) corporate_client_id: Uuid,
}

pub(super) async fn receipt(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<ReceiptRef>, sqlx::Error> {
    sqlx::query_as!(
        ReceiptRef,
        "SELECT b2b_invoice_id, corporate_client_id FROM app.b2b_payment_receipt WHERE id = $1",
        id,
    )
    .fetch_optional(conn)
    .await
}

/// Satu kasus antrean Keuangan: penerimaan dana yang tidak dapat dipakai melunasi otomatis.
pub(super) struct CaseRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) amount_idr: i64,
    pub(super) assessment: String,
    pub(super) invoice_number: String,
    pub(super) company_legal_name: String,
    pub(super) noted: bool,
}

/// Antrean kasus terbaru dulu (US-1925 AC1, US-1922 AC4). `noted` = sudah ada catatan asal yang tidak ditolak.
pub(super) async fn cases(pool: &PgPool, limit: i64) -> Result<Vec<CaseRow>, sqlx::Error> {
    sqlx::query_as!(
        CaseRow,
        r#"SELECT r.id, r.created_at, r.amount_idr, r.assessment, i.invoice_number, i.company_legal_name,
                  EXISTS (SELECT 1 FROM app.b2b_manual_settlement_note n
                           WHERE n.b2b_payment_receipt_id = r.id AND n.reverses_id IS NULL
                             AND NOT EXISTS (SELECT 1 FROM app.b2b_manual_settlement_note_decision d
                                              WHERE d.b2b_manual_settlement_note_id = n.id
                                                AND d.decision = 'rejected')) AS "noted!"
           FROM app.b2b_payment_receipt r
           JOIN app.b2b_invoice i ON i.id = r.b2b_invoice_id
           WHERE r.assessment <> 'capturable'
           ORDER BY r.created_at DESC, r.id DESC
           LIMIT $1"#,
        limit,
    )
    .fetch_all(pool)
    .await
}

// ===== Catatan penyelesaian =====

/// Catatan baru (T).
pub(super) struct NewNote<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) case_kind: &'a str,
    pub(super) b2b_invoice_id: Option<Uuid>,
    pub(super) corporate_client_id: Option<Uuid>,
    pub(super) b2b_payment_receipt_id: Option<Uuid>,
    pub(super) amount_idr: i64,
    pub(super) counterparty_kind: &'a str,
    pub(super) summary_enc: &'a [u8],
    pub(super) data_key_id: Uuid,
    pub(super) evidence_stored_file_id: Uuid,
    pub(super) reverses_id: Option<Uuid>,
}

pub(super) async fn insert_note(
    conn: &mut PgConnection,
    n: &NewNote<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.b2b_manual_settlement_note \
             (id, created_by, case_kind, b2b_invoice_id, corporate_client_id, b2b_payment_receipt_id, amount_idr, \
              counterparty_kind, summary_enc, data_key_id, evidence_stored_file_id, reverses_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        n.id,
        n.created_by,
        n.case_kind,
        n.b2b_invoice_id,
        n.corporate_client_id,
        n.b2b_payment_receipt_id,
        n.amount_idr,
        n.counterparty_kind,
        n.summary_enc,
        n.data_key_id,
        n.evidence_stored_file_id,
        n.reverses_id,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Satu catatan beserta keputusan dan pembalik hidupnya (tanpa ringkasan terenkripsi).
pub(super) struct NoteRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) created_by: Uuid,
    pub(super) case_kind: String,
    pub(super) b2b_invoice_id: Option<Uuid>,
    pub(super) corporate_client_id: Option<Uuid>,
    pub(super) invoice_number: Option<String>,
    pub(super) company_legal_name: Option<String>,
    pub(super) b2b_payment_receipt_id: Option<Uuid>,
    pub(super) amount_idr: i64,
    pub(super) counterparty_kind: String,
    pub(super) reverses_id: Option<Uuid>,
    pub(super) decision: Option<String>,
    pub(super) decided_by: Option<Uuid>,
    pub(super) decided_at: Option<OffsetDateTime>,
    pub(super) reversal_id: Option<Uuid>,
    pub(super) reversal_decision: Option<String>,
}

/// Daftar catatan terbaru dulu (paling banyak `limit`).
pub(super) async fn notes(pool: &PgPool, limit: i64) -> Result<Vec<NoteRow>, sqlx::Error> {
    sqlx::query_as!(
        NoteRow,
        r#"SELECT n.id, n.created_at, n.created_by, n.case_kind, n.b2b_invoice_id, n.corporate_client_id,
                  i.invoice_number AS "invoice_number?", i.company_legal_name AS "company_legal_name?",
                  n.b2b_payment_receipt_id, n.amount_idr, n.counterparty_kind, n.reverses_id,
                  d.decision AS "decision?", d.created_by AS "decided_by?", d.created_at AS "decided_at?",
                  rv.id AS "reversal_id?", rv.decision AS "reversal_decision?"
           FROM app.b2b_manual_settlement_note n
           LEFT JOIN app.b2b_invoice i ON i.id = n.b2b_invoice_id
           LEFT JOIN app.b2b_manual_settlement_note_decision d ON d.b2b_manual_settlement_note_id = n.id
           LEFT JOIN LATERAL (
             SELECT r.id, rd.decision
             FROM app.b2b_manual_settlement_note r
             LEFT JOIN app.b2b_manual_settlement_note_decision rd ON rd.b2b_manual_settlement_note_id = r.id
             WHERE r.reverses_id = n.id AND rd.decision IS DISTINCT FROM 'rejected'
             ORDER BY r.created_at DESC, r.id DESC
             LIMIT 1) rv ON true
           ORDER BY n.created_at DESC, n.id DESC
           LIMIT $1"#,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Isi terenkripsi dan berkas satu catatan.
pub(super) struct NoteSecretRow {
    pub(super) summary_enc: Vec<u8>,
    pub(super) data_key_id: Uuid,
    pub(super) evidence_stored_file_id: Uuid,
}

/// Satu catatan (`None` bila tidak ada).
pub(super) async fn note(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<(NoteRow, NoteSecretRow)>, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT n.id, n.created_at, n.created_by, n.case_kind, n.b2b_invoice_id, n.corporate_client_id,
                  i.invoice_number AS "invoice_number?", i.company_legal_name AS "company_legal_name?",
                  n.b2b_payment_receipt_id, n.amount_idr, n.counterparty_kind, n.reverses_id,
                  n.summary_enc, n.data_key_id, n.evidence_stored_file_id,
                  d.decision AS "decision?", d.created_by AS "decided_by?", d.created_at AS "decided_at?",
                  rv.id AS "reversal_id?", rv.decision AS "reversal_decision?"
           FROM app.b2b_manual_settlement_note n
           LEFT JOIN app.b2b_invoice i ON i.id = n.b2b_invoice_id
           LEFT JOIN app.b2b_manual_settlement_note_decision d ON d.b2b_manual_settlement_note_id = n.id
           LEFT JOIN LATERAL (
             SELECT r.id, rd.decision
             FROM app.b2b_manual_settlement_note r
             LEFT JOIN app.b2b_manual_settlement_note_decision rd ON rd.b2b_manual_settlement_note_id = r.id
             WHERE r.reverses_id = n.id AND rd.decision IS DISTINCT FROM 'rejected'
             ORDER BY r.created_at DESC, r.id DESC
             LIMIT 1) rv ON true
           WHERE n.id = $1"#,
        id,
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|r| {
        (
            NoteRow {
                id: r.id,
                created_at: r.created_at,
                created_by: r.created_by,
                case_kind: r.case_kind,
                b2b_invoice_id: r.b2b_invoice_id,
                corporate_client_id: r.corporate_client_id,
                invoice_number: r.invoice_number,
                company_legal_name: r.company_legal_name,
                b2b_payment_receipt_id: r.b2b_payment_receipt_id,
                amount_idr: r.amount_idr,
                counterparty_kind: r.counterparty_kind,
                reverses_id: r.reverses_id,
                decision: r.decision,
                decided_by: r.decided_by,
                decided_at: r.decided_at,
                reversal_id: r.reversal_id,
                reversal_decision: r.reversal_decision,
            },
            NoteSecretRow {
                summary_enc: r.summary_enc,
                data_key_id: r.data_key_id,
                evidence_stored_file_id: r.evidence_stored_file_id,
            },
        )
    }))
}

pub(super) async fn insert_note_decision(
    conn: &mut PgConnection,
    id: Uuid,
    decided_by: Uuid,
    note_id: Uuid,
    decision: &str,
    entered_by: Uuid,
) -> Result<OffsetDateTime, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO app.b2b_manual_settlement_note_decision \
             (id, created_by, b2b_manual_settlement_note_id, decision, entered_by) \
         VALUES ($1, $2, $3, $4, $5) RETURNING created_at",
        id,
        decided_by,
        note_id,
        decision,
        entered_by,
    )
    .fetch_one(conn)
    .await
}

/// Klien catatan (untuk rujukan penutupan): `None` = catatan tidak ada; `Some(None)` = catatan tanpa invoice.
pub(super) async fn note_client(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<Option<Uuid>>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT corporate_client_id FROM app.b2b_manual_settlement_note WHERE id = $1",
        id,
    )
    .fetch_optional(conn)
    .await
}

// ===== Penutupan manual =====

/// Proyeksi pesanan terkunci (`FOR UPDATE`).
pub(super) struct LockedState {
    pub(super) status: String,
    pub(super) version: i32,
}

pub(super) async fn lock_order_state(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Option<LockedState>, sqlx::Error> {
    sqlx::query_as!(
        LockedState,
        "SELECT status, version FROM app.corporate_order_state \
         WHERE corporate_order_id = $1 AND corporate_client_id = $2 FOR UPDATE",
        order_id,
        client_id,
    )
    .fetch_optional(conn)
    .await
}

/// Pesanan sudah punya pengajuan penutupan yang belum diputuskan.
pub(super) async fn pending_closure_exists(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM app.corporate_order_manual_closure c
             WHERE c.corporate_order_id = $1
               AND NOT EXISTS (SELECT 1 FROM app.corporate_order_manual_closure_decision d
                                WHERE d.corporate_order_manual_closure_id = c.id)) AS "exists!""#,
        order_id,
    )
    .fetch_one(conn)
    .await
}

/// Pengajuan penutupan baru (T).
pub(super) struct NewClosure<'a> {
    pub(super) id: Uuid,
    pub(super) requested_by: Uuid,
    pub(super) corporate_order_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) from_status: &'a str,
    pub(super) from_version: i32,
    pub(super) reason_enc: &'a [u8],
    pub(super) data_key_id: Uuid,
    pub(super) note_id: Option<Uuid>,
}

pub(super) async fn insert_closure(
    conn: &mut PgConnection,
    c: &NewClosure<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.corporate_order_manual_closure \
             (id, requested_by, corporate_order_id, corporate_client_id, from_status, from_version, reason_enc, \
              data_key_id, b2b_manual_settlement_note_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        c.id,
        c.requested_by,
        c.corporate_order_id,
        c.corporate_client_id,
        c.from_status,
        c.from_version,
        c.reason_enc,
        c.data_key_id,
        c.note_id,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Satu pengajuan penutupan beserta keputusan, status pesanan terkini, dan invoice berlaku pesanan.
pub(super) struct ClosureRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) requested_by: Uuid,
    pub(super) corporate_order_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) from_status: String,
    pub(super) from_version: i32,
    pub(super) note_id: Option<Uuid>,
    pub(super) decision: Option<String>,
    pub(super) decided_by: Option<Uuid>,
    pub(super) decided_at: Option<OffsetDateTime>,
    pub(super) order_status: String,
    pub(super) invoice_number: Option<String>,
    pub(super) company_legal_name: Option<String>,
}

/// Daftar pengajuan terbaru dulu (paling banyak `limit`).
pub(super) async fn closures(pool: &PgPool, limit: i64) -> Result<Vec<ClosureRow>, sqlx::Error> {
    sqlx::query_as!(
        ClosureRow,
        r#"SELECT c.id, c.created_at, c.requested_by, c.corporate_order_id, c.corporate_client_id, c.from_status,
                  c.from_version, c.b2b_manual_settlement_note_id AS note_id,
                  d.decision AS "decision?", d.decided_by AS "decided_by?", d.created_at AS "decided_at?",
                  s.status AS order_status,
                  inv.invoice_number AS "invoice_number?", inv.company_legal_name AS "company_legal_name?"
           FROM app.corporate_order_manual_closure c
           JOIN app.corporate_order_state s ON s.corporate_order_id = c.corporate_order_id
           LEFT JOIN app.corporate_order_manual_closure_decision d ON d.corporate_order_manual_closure_id = c.id
           LEFT JOIN LATERAL (
             SELECT i.invoice_number, i.company_legal_name FROM app.b2b_invoice i
             WHERE i.corporate_order_id = c.corporate_order_id
             ORDER BY i.issued_at DESC, i.id DESC LIMIT 1) inv ON true
           ORDER BY c.created_at DESC, c.id DESC
           LIMIT $1"#,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Isi terenkripsi satu pengajuan.
pub(super) struct ClosureSecretRow {
    pub(super) reason_enc: Vec<u8>,
    pub(super) data_key_id: Uuid,
}

/// Satu pengajuan (`None` bila tidak ada).
pub(super) async fn closure(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<(ClosureRow, ClosureSecretRow)>, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT c.id, c.created_at, c.requested_by, c.corporate_order_id, c.corporate_client_id, c.from_status,
                  c.from_version, c.b2b_manual_settlement_note_id AS note_id, c.reason_enc, c.data_key_id,
                  d.decision AS "decision?", d.decided_by AS "decided_by?", d.created_at AS "decided_at?",
                  s.status AS order_status,
                  inv.invoice_number AS "invoice_number?", inv.company_legal_name AS "company_legal_name?"
           FROM app.corporate_order_manual_closure c
           JOIN app.corporate_order_state s ON s.corporate_order_id = c.corporate_order_id
           LEFT JOIN app.corporate_order_manual_closure_decision d ON d.corporate_order_manual_closure_id = c.id
           LEFT JOIN LATERAL (
             SELECT i.invoice_number, i.company_legal_name FROM app.b2b_invoice i
             WHERE i.corporate_order_id = c.corporate_order_id
             ORDER BY i.issued_at DESC, i.id DESC LIMIT 1) inv ON true
           WHERE c.id = $1"#,
        id,
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|r| {
        (
            ClosureRow {
                id: r.id,
                created_at: r.created_at,
                requested_by: r.requested_by,
                corporate_order_id: r.corporate_order_id,
                corporate_client_id: r.corporate_client_id,
                from_status: r.from_status,
                from_version: r.from_version,
                note_id: r.note_id,
                decision: r.decision,
                decided_by: r.decided_by,
                decided_at: r.decided_at,
                order_status: r.order_status,
                invoice_number: r.invoice_number,
                company_legal_name: r.company_legal_name,
            },
            ClosureSecretRow {
                reason_enc: r.reason_enc,
                data_key_id: r.data_key_id,
            },
        )
    }))
}

/// Keputusan sudah ada untuk pengajuan ini (dibaca setelah proyeksi pesanan dikunci).
pub(super) async fn closure_decided(
    conn: &mut PgConnection,
    closure_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.corporate_order_manual_closure_decision
                          WHERE corporate_order_manual_closure_id = $1) AS "exists!""#,
        closure_id,
    )
    .fetch_one(conn)
    .await
}

pub(super) async fn insert_closure_decision(
    conn: &mut PgConnection,
    closure_id: Uuid,
    decision: &str,
    requested_by: Uuid,
    decided_by: Uuid,
) -> Result<OffsetDateTime, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO app.corporate_order_manual_closure_decision \
             (id, corporate_order_manual_closure_id, decision, requested_by, decided_by) \
         VALUES ($1, $2, $3, $4, $5) RETURNING created_at",
        foundation::new_id(),
        closure_id,
        decision,
        requested_by,
        decided_by,
    )
    .fetch_one(conn)
    .await
}
