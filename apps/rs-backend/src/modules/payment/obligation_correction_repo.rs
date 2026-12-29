//! SQL koreksi kewajiban rekanan (TD-2740, TD-1800; keputusan owner P1/P2 2026-12-28; DD A14.11-A14.13, migrasi
//! 20261228910000). Semua tabel T hanya `INSERT` (ADR-004): pembalik = baris `partner_obligation` baru, pengajuan dan
//! keputusan = baris baru, kewajiban pengganti = kewajiban baru dengan riwayat status sendiri. Penjaga DB
//! (`fn_partner_obligation_guard`, `fn_po_rev_req_guard`, `fn_po_rev_dec_guard`) adalah lapis kedua; aplikasi memeriksa
//! lebih dulu di bawah kunci proyeksi kewajiban ([`super::refund_finance_repo::lock_obligation`], TD-2780 butir 3).

use super::refund_finance_repo::ObligationRow;
use foundation::{CorrelationId, Uuid};
use sqlx::PgConnection;
use time::OffsetDateTime;

/// Nama constraint galat database (lapis kedua; dipetakan ke kode respons oleh service).
pub(super) fn constraint_of(e: &sqlx::Error) -> Option<String> {
    e.as_database_error()
        .and_then(|d| d.constraint())
        .map(str::to_owned)
}

/// Baris pembalik atas kewajiban `original` (menyalin refund, rekanan, kelompok penanggung, dan nominal). Kewajiban
/// Selesai wajib membawa `request_id` pengajuan yang disetujui (penjaga `ck_partner_obligation_reversal_approved`).
pub(super) async fn insert_reversal(
    conn: &mut PgConnection,
    id: Uuid,
    original: &ObligationRow,
    created_by: Uuid,
    request_id: Option<Uuid>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.partner_obligation (id, created_by, refund_id, partner_id, liability_group, amount_idr, \
                                             reverses_partner_obligation_id, partner_obligation_reversal_request_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        id,
        created_by,
        original.refund_id,
        original.partner_id,
        original.liability_group,
        original.amount_idr,
        original.id,
        request_id,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Baris pembalik kewajiban `obligation_id` bila ada: (ID pembalik, pengajuan yang dirujuknya).
pub(super) async fn reversal_of(
    conn: &mut PgConnection,
    obligation_id: Uuid,
) -> Result<Option<(Uuid, Option<Uuid>)>, sqlx::Error> {
    let row = sqlx::query!(
        "SELECT id, partner_obligation_reversal_request_id FROM app.partner_obligation \
          WHERE reverses_partner_obligation_id = $1",
        obligation_id,
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|r| (r.id, r.partner_obligation_reversal_request_id)))
}

/// Pengajuan pembalikan kewajiban `obligation_id` yang belum diputuskan, bila ada.
pub(super) async fn pending_request(
    conn: &mut PgConnection,
    obligation_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT r.id FROM app.partner_obligation_reversal_request r \
          WHERE r.partner_obligation_id = $1 \
            AND NOT EXISTS (SELECT 1 FROM app.partner_obligation_reversal_decision d \
                             WHERE d.partner_obligation_reversal_request_id = r.id)",
        obligation_id,
    )
    .fetch_optional(conn)
    .await
}

/// Isian pengajuan pembalikan.
pub(super) struct NewRequest<'a> {
    pub(super) id: Uuid,
    pub(super) requested_by: Uuid,
    pub(super) partner_obligation_id: Uuid,
    pub(super) from_version: i32,
    pub(super) reason_enc: &'a [u8],
    pub(super) data_key_id: Uuid,
}

/// Menyimpan pengajuan pembalikan kewajiban Selesai (status asal `settled` pada `from_version`).
pub(super) async fn insert_request(
    conn: &mut PgConnection,
    r: &NewRequest<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.partner_obligation_reversal_request \
             (id, requested_by, partner_obligation_id, from_status, from_version, reason_enc, data_key_id) \
         VALUES ($1, $2, $3, 'settled', $4, $5, $6)",
        r.id,
        r.requested_by,
        r.partner_obligation_id,
        r.from_version,
        r.reason_enc,
        r.data_key_id,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Pengajuan pembalikan beserta keputusannya (bila ada).
#[derive(Debug, Clone)]
pub(super) struct RequestRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) requested_by: Uuid,
    pub(super) partner_obligation_id: Uuid,
    pub(super) reason_enc: Vec<u8>,
    pub(super) data_key_id: Uuid,
    pub(super) decision: Option<String>,
    pub(super) decided_by: Option<Uuid>,
    pub(super) decided_at: Option<OffsetDateTime>,
    pub(super) refund_id: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) liability_group: String,
    pub(super) amount_idr: i64,
    pub(super) patient_order_id: Uuid,
}

/// Pengajuan `id` beserta keputusannya; `None` bila tidak ada.
pub(super) async fn request(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<RequestRow>, sqlx::Error> {
    sqlx::query_as!(
        RequestRow,
        r#"SELECT q.id, q.created_at, q.requested_by, q.partner_obligation_id, q.reason_enc, q.data_key_id,
                  d.decision AS "decision?", d.decided_by AS "decided_by?", d.created_at AS "decided_at?",
                  o.refund_id, o.partner_id, o.liability_group, o.amount_idr, r.patient_order_id
             FROM app.partner_obligation_reversal_request q
             JOIN app.partner_obligation o ON o.id = q.partner_obligation_id
             JOIN app.refund r ON r.id = o.refund_id
             LEFT JOIN app.partner_obligation_reversal_decision d ON d.partner_obligation_reversal_request_id = q.id
            WHERE q.id = $1"#,
        id,
    )
    .fetch_optional(conn)
    .await
}

/// Pengajuan berstatus `status` (`pending_approval`, `approved`, `rejected`), paling lama dulu, sesudah posisi `after`,
/// paling banyak `limit`.
pub(super) async fn request_page(
    conn: &mut PgConnection,
    status: &str,
    after: Option<(OffsetDateTime, Uuid)>,
    limit: i64,
) -> Result<Vec<RequestRow>, sqlx::Error> {
    let (after_at, after_id) = after.unzip();
    sqlx::query_as!(
        RequestRow,
        r#"SELECT q.id, q.created_at, q.requested_by, q.partner_obligation_id, q.reason_enc, q.data_key_id,
                  d.decision AS "decision?", d.decided_by AS "decided_by?", d.created_at AS "decided_at?",
                  o.refund_id, o.partner_id, o.liability_group, o.amount_idr, r.patient_order_id
             FROM app.partner_obligation_reversal_request q
             JOIN app.partner_obligation o ON o.id = q.partner_obligation_id
             JOIN app.refund r ON r.id = o.refund_id
             LEFT JOIN app.partner_obligation_reversal_decision d ON d.partner_obligation_reversal_request_id = q.id
            WHERE CASE $1::text WHEN 'pending_approval' THEN d.id IS NULL ELSE d.decision = $1 END
              AND ($2::timestamptz IS NULL OR (q.created_at, q.id) > ($2, $3::uuid))
            ORDER BY q.created_at, q.id
            LIMIT $4"#,
        status,
        after_at,
        after_id,
        limit,
    )
    .fetch_all(conn)
    .await
}

/// Menyimpan keputusan orang kedua (`approved` atau `rejected`).
pub(super) async fn insert_decision(
    conn: &mut PgConnection,
    request_id: Uuid,
    decision: &str,
    requested_by: Uuid,
    decided_by: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.partner_obligation_reversal_decision \
             (id, partner_obligation_reversal_request_id, decision, requested_by, decided_by) \
         VALUES ($1, $2, $3, $4, $5)",
        foundation::new_id(),
        request_id,
        decision,
        requested_by,
        decided_by,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Pengganti yang sudah diterbitkan untuk kewajiban yang dibalik `obligation_id`: (ID, nominal).
pub(super) async fn replacement_of(
    conn: &mut PgConnection,
    obligation_id: Uuid,
) -> Result<Option<(Uuid, i64)>, sqlx::Error> {
    let row = sqlx::query!(
        "SELECT id, amount_idr FROM app.partner_obligation WHERE reissues_partner_obligation_id = $1",
        obligation_id,
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|r| (r.id, r.amount_idr)))
}

/// Kewajiban pengganti atas kewajiban yang dibalik `original` lahir "Terbuka": baris kewajiban, riwayat versi 1 oleh
/// Keuangan, dan proyeksi versi 1 (pola mesin refund, DD A14.12-A14.13).
pub(super) async fn insert_replacement(
    conn: &mut PgConnection,
    id: Uuid,
    original: &ObligationRow,
    amount_idr: i64,
    finance_account_id: Uuid,
    correlation_id: CorrelationId,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.partner_obligation (id, created_by, refund_id, partner_id, liability_group, amount_idr, \
                                             reissues_partner_obligation_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        id,
        finance_account_id,
        original.refund_id,
        original.partner_id,
        original.liability_group,
        amount_idr,
        original.id,
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "INSERT INTO app.partner_obligation_status_event \
             (id, partner_obligation_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) \
         VALUES ($1, $2, 1, NULL, 'open', 'rs_admin', $3, $4)",
        foundation::new_id(),
        id,
        finance_account_id,
        correlation_id.as_uuid(),
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "INSERT INTO app.partner_obligation_state (partner_obligation_id, status, version) VALUES ($1, 'open', 1)",
        id,
    )
    .execute(conn)
    .await
    .map(|_| ())
}
