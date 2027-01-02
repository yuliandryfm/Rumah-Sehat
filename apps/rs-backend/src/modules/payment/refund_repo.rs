//! SQL refund pasien (US-805, US-806, US-808; DD A14.1-A14.4, A14.11-A14.13): `refund`, `refund_status_event`,
//! `refund_state`, `refund_execution_attempt`, `partner_obligation`, `partner_obligation_status_event`,
//! `partner_obligation_state`. Tabel T dan R hanya `INSERT` (ADR-004); proyeksi lewat `status_flow`.

use super::refund_domain::RefundStatus;
use foundation::{CorrelationId, Uuid};
use sqlx::{PgConnection, PgPool};
use status_flow::{Appended, Current, StatusStore, Step};
use time::OffsetDateTime;

/// Satu refund per pesanan (kecuali RF-12/13/14), lapis DB.
pub(super) const REFUND_ORDER_UNIQUE: &str = "uqp_refund_patient_order_id";
/// Satu refund per penerimaan dana, lapis DB.
pub(super) const REFUND_RECEIPT_UNIQUE: &str = "uq_refund_payment_receipt_id";

/// Tangkapan dana pesanan beserta percobaan dan penerimaannya.
pub(super) struct CapturedRow {
    pub(super) receipt_id: Uuid,
    pub(super) attempt_id: Uuid,
    pub(super) order_price_lock_id: Uuid,
    pub(super) amount_idr: i64,
    pub(super) received_at: OffsetDateTime,
}

/// Tangkapan dana pesanan `order_id` (paling banyak satu, `uq_payment_capture_patient_order_id`).
pub(super) async fn captured_of_order(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<CapturedRow>, sqlx::Error> {
    sqlx::query_as!(
        CapturedRow,
        "SELECT c.payment_receipt_id AS receipt_id, c.payment_attempt_id AS attempt_id, a.order_price_lock_id, \
                c.amount_idr, r.received_at \
           FROM app.payment_capture c \
           JOIN app.payment_receipt r ON r.id = c.payment_receipt_id \
           JOIN app.payment_attempt a ON a.id = c.payment_attempt_id \
          WHERE c.patient_order_id = $1",
        order_id,
    )
    .fetch_optional(conn)
    .await
}

/// Penerimaan dana `receipt_id` sudah punya refund (paling banyak satu, `uq_refund_payment_receipt_id`).
pub(super) async fn receipt_refunded(
    conn: &mut PgConnection,
    receipt_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.refund WHERE payment_receipt_id = $1) AS "e!""#,
        receipt_id,
    )
    .fetch_one(conn)
    .await
}

/// Baris refund baru.
pub(super) struct NewRefund<'a> {
    pub(super) id: Uuid,
    pub(super) order_id: Uuid,
    pub(super) receipt_id: Uuid,
    pub(super) attempt_id: Uuid,
    pub(super) refund_case: &'a str,
    pub(super) liability_group: &'a str,
    pub(super) amount_idr: i64,
    /// Pembuat refund: admin yang menyetujui klaim; `None` untuk refund otomatis (DD A14.1 STD-T).
    pub(super) created_by: Option<Uuid>,
    /// Klaim asal refund kasus klaim (DD A14.1, US-807 AC3); `None` untuk kasus lain.
    pub(super) claim_id: Option<Uuid>,
}

pub(super) async fn insert_refund(
    conn: &mut PgConnection,
    r: &NewRefund<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.refund \
             (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, liability_group, amount_idr, \
              created_by, claim_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        r.id,
        r.order_id,
        r.receipt_id,
        r.attempt_id,
        r.refund_case,
        r.liability_group,
        r.amount_idr,
        r.created_by,
        r.claim_id,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Baris kewajiban rekanan baru.
pub(super) struct NewObligation<'a> {
    pub(super) id: Uuid,
    pub(super) refund_id: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) liability_group: &'a str,
    pub(super) amount_idr: i64,
}

/// Kewajiban rekanan lahir "Terbuka" (event versi 1 oleh sistem dan proyeksi versi 1, DD A14.12-A14.13).
pub(super) async fn insert_obligation_open(
    conn: &mut PgConnection,
    o: &NewObligation<'_>,
    correlation_id: CorrelationId,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr) \
         VALUES ($1, $2, $3, $4, $5)",
        o.id,
        o.refund_id,
        o.partner_id,
        o.liability_group,
        o.amount_idr,
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "INSERT INTO app.partner_obligation_status_event \
             (id, partner_obligation_id, version, from_status, to_status, actor_type, correlation_id) \
         VALUES ($1, $2, 1, NULL, 'open', 'system', $3)",
        foundation::new_id(),
        o.id,
        correlation_id.as_uuid(),
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "INSERT INTO app.partner_obligation_state (partner_obligation_id, status, version) VALUES ($1, 'open', 1)",
        o.id,
    )
    .execute(&mut *conn)
    .await
    .map(|_| ())
}

/// Galat jalur tulis status refund.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RefundRepoError {
    NotFound,
    Corrupt,
    Database,
}

/// Pelaku perubahan status refund (kolom `actor_type` dan `actor_account_id`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StatusActor {
    /// Proses otomatis (job, aturan sistem).
    System,
    /// Keuangan (memproses ulang refund gagal).
    Finance(Uuid),
    /// Layanan Pelanggan atau Super Admin yang menyetujui klaim (refund lahir dari keputusan itu, US-807 AC3).
    ClaimDecider(Uuid),
}

/// Jalur tulis status satu refund (ADR-008 butir 2).
pub(super) struct RefundStatusStore<'c> {
    pub(super) conn: &'c mut PgConnection,
    pub(super) refund_id: Uuid,
    pub(super) actor: StatusActor,
    pub(super) reason_code: Option<&'static str>,
    pub(super) correlation_id: CorrelationId,
}

impl StatusStore<RefundStatus> for RefundStatusStore<'_> {
    type Error = RefundRepoError;

    async fn current(&mut self) -> Result<Option<Current<RefundStatus>>, RefundRepoError> {
        let row = sqlx::query!(
            r#"SELECT s.status AS "status?", s.version AS "version?"
               FROM app.refund r
               LEFT JOIN app.refund_state s ON s.refund_id = r.id
               WHERE r.id = $1"#,
            self.refund_id,
        )
        .fetch_optional(&mut *self.conn)
        .await
        .map_err(|_| RefundRepoError::Database)?
        .ok_or(RefundRepoError::NotFound)?;
        match (row.status, row.version) {
            (None, None) => Ok(None),
            (Some(status), Some(version)) => Ok(Some(Current {
                status: RefundStatus::parse(&status).ok_or(RefundRepoError::Corrupt)?,
                version,
            })),
            _ => Err(RefundRepoError::Corrupt),
        }
    }

    async fn append(&mut self, step: Step<RefundStatus>) -> Result<Appended, RefundRepoError> {
        let (actor_type, actor_account) = match self.actor {
            StatusActor::System => ("system", None),
            StatusActor::Finance(id) | StatusActor::ClaimDecider(id) => ("rs_admin", Some(id)),
        };
        let n = sqlx::query!(
            "INSERT INTO app.refund_status_event \
                 (id, refund_id, version, from_status, to_status, reason_code, actor_type, actor_account_id, \
                  correlation_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
             ON CONFLICT ON CONSTRAINT uq_refund_status_event_refund_id_version DO NOTHING",
            foundation::new_id(),
            self.refund_id,
            step.version,
            step.from.map(RefundStatus::as_str),
            step.to.as_str(),
            self.reason_code,
            actor_type,
            actor_account,
            self.correlation_id.as_uuid(),
        )
        .execute(&mut *self.conn)
        .await
        .map_err(|_| RefundRepoError::Database)?
        .rows_affected();
        Ok(if n == 1 {
            Appended::Inserted
        } else {
            Appended::Lost
        })
    }

    async fn project(&mut self, step: Step<RefundStatus>) -> Result<bool, RefundRepoError> {
        let n = if step.version == 1 {
            sqlx::query!(
                "INSERT INTO app.refund_state (refund_id, status, version) VALUES ($1, $2, 1)",
                self.refund_id,
                step.to.as_str(),
            )
            .execute(&mut *self.conn)
            .await
        } else {
            sqlx::query!(
                "UPDATE app.refund_state SET status = $2, version = $3, updated_at = now() \
                 WHERE refund_id = $1 AND version = $3 - 1",
                self.refund_id,
                step.to.as_str(),
                step.version,
            )
            .execute(&mut *self.conn)
            .await
        }
        .map_err(|_| RefundRepoError::Database)?
        .rows_affected();
        Ok(n == 1)
    }
}

/// Ringkasan refund satu pesanan untuk pasien.
#[derive(Debug, Clone)]
pub(super) struct OrderRefundRow {
    pub(super) patient_order_id: Uuid,
    pub(super) status: String,
    pub(super) amount_idr: i64,
    pub(super) created_at: OffsetDateTime,
    pub(super) updated_at: OffsetDateTime,
}

/// Refund pesanan `order_ids`, terbaru lebih dulu. Tanpa pemeriksaan kepemilikan: pemanggil hanya mengirim ID pesanan
/// milik pasien pemanggil.
pub(super) async fn refunds_of_orders(
    pool: &PgPool,
    order_ids: &[Uuid],
) -> Result<Vec<OrderRefundRow>, sqlx::Error> {
    sqlx::query_as!(
        OrderRefundRow,
        "SELECT r.patient_order_id, s.status, r.amount_idr, r.created_at, s.updated_at \
           FROM app.refund r JOIN app.refund_state s ON s.refund_id = r.id \
          WHERE r.patient_order_id = ANY($1::uuid[]) \
          ORDER BY r.created_at DESC, r.id DESC",
        order_ids,
    )
    .fetch_all(pool)
    .await
}

/// Refund yang menunggu panggilan pertama ke penyedia pada putaran `processing` ini (paling lama dulu). Putaran =
/// versi proyeksi saat ini (`round_version`, TD-1610), bukan perbandingan jam.
pub(super) async fn pending_dispatch(pool: &PgPool, limit: i64) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT s.refund_id FROM app.refund_state s \
          WHERE s.status = 'processing' \
            AND NOT EXISTS (SELECT 1 FROM app.refund_execution_attempt a \
                             WHERE a.refund_id = s.refund_id AND a.round_version = s.version \
                               AND a.phase = 'dispatch') \
          ORDER BY s.updated_at, s.refund_id LIMIT $1",
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Refund yang statusnya perlu ditanyakan ke penyedia (AB-35): "Perlu dicek", atau `processing` yang putarannya sudah
/// punya hasil panggilan (`result`), atau yang `dispatch`-nya lebih tua dari `grace_secs` tanpa hasil (instans
/// pengirim berhenti di tengah panggilan). Refund yang baru dikirim instans lain dan panggilannya masih berjalan tidak
/// ditanyakan (TD-1614). Umur dibandingkan dengan jam database, sama dengan `created_at`. Paling lama dulu.
pub(super) async fn awaiting_confirmation(
    pool: &PgPool,
    grace_secs: f64,
    limit: i64,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT s.refund_id FROM app.refund_state s \
          WHERE s.status = 'needs_review' \
             OR (s.status = 'processing' \
                 AND EXISTS (SELECT 1 FROM app.refund_execution_attempt a \
                              WHERE a.refund_id = s.refund_id AND a.round_version = s.version \
                                AND (a.phase = 'result' \
                                     OR a.created_at <= now() - make_interval(secs => $1)))) \
          ORDER BY s.updated_at, s.refund_id LIMIT $2",
        grace_secs,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Mengunci proyeksi refund `refund_id` (`FOR UPDATE`) dan menjawab apakah ada `dispatch` yang lebih muda dari
/// `grace_secs` menurut jam database (TD-1614: "kunci tidak dikenal penyedia" belum boleh dianggap Gagal karena
/// panggilannya mungkin belum sampai). `None` bila refund tidak punya proyeksi.
pub(super) async fn lock_with_recent_dispatch(
    conn: &mut PgConnection,
    refund_id: Uuid,
    grace_secs: f64,
) -> Result<Option<bool>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.refund_execution_attempt a
                           WHERE a.refund_id = s.refund_id AND a.phase = 'dispatch'
                             AND a.created_at > now() - make_interval(secs => $2)) AS "recent!"
             FROM app.refund_state s WHERE s.refund_id = $1
              FOR UPDATE OF s"#,
        refund_id,
        grace_secs,
    )
    .fetch_optional(conn)
    .await
}

/// Refund "Diproses" sejak `before` atau lebih lama (PB-19, AB-35), paling lama dulu.
pub(super) async fn stale_processing(
    pool: &PgPool,
    before: OffsetDateTime,
    limit: i64,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT refund_id FROM app.refund_state \
          WHERE status = 'processing' AND updated_at <= $1 \
          ORDER BY updated_at, refund_id LIMIT $2",
        before,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Refund yang siap dipanggil ke penyedia.
pub(super) struct DispatchRow {
    pub(super) amount_idr: i64,
    pub(super) gateway_order_ref: String,
    /// Versi proyeksi = putaran `processing` yang diklaim (`round_version`).
    pub(super) round_version: i32,
}

/// Mengunci proyeksi refund `refund_id` bila `processing` dan belum dikirim ke penyedia pada putarannya
/// (`FOR UPDATE SKIP LOCKED`: refund yang sedang dipegang pekerja lain dilewati).
pub(super) async fn lock_dispatchable(
    conn: &mut PgConnection,
    refund_id: Uuid,
) -> Result<Option<DispatchRow>, sqlx::Error> {
    sqlx::query_as!(
        DispatchRow,
        "SELECT r.amount_idr, a.gateway_order_ref, s.version AS round_version \
           FROM app.refund_state s \
           JOIN app.refund r ON r.id = s.refund_id \
           JOIN app.payment_attempt a ON a.id = r.payment_attempt_id \
          WHERE s.refund_id = $1 AND s.status = 'processing' \
            AND NOT EXISTS (SELECT 1 FROM app.refund_execution_attempt x \
                             WHERE x.refund_id = s.refund_id AND x.round_version = s.version \
                               AND x.phase = 'dispatch') \
            FOR UPDATE OF s SKIP LOCKED",
        refund_id,
    )
    .fetch_optional(conn)
    .await
}

/// Catatan eksekusi baru untuk putaran `round_version` (nomor berikutnya per refund; urutan dan putaran ditegakkan
/// trigger).
pub(super) async fn insert_attempt(
    conn: &mut PgConnection,
    refund_id: Uuid,
    round_version: i32,
    phase: &str,
    outcome: &str,
    gateway_refund_ref: Option<&str>,
    error_code: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.refund_execution_attempt \
             (id, refund_id, attempt_no, round_version, phase, outcome, gateway_refund_ref, error_code) \
         SELECT $1, $2, coalesce(max(a.attempt_no), 0) + 1, $3, $4, $5, $6, $7 \
           FROM app.refund_execution_attempt a WHERE a.refund_id = $2",
        foundation::new_id(),
        refund_id,
        round_version,
        phase,
        outcome,
        gateway_refund_ref,
        error_code,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Fakta refund untuk eksekusi dan event.
pub(super) struct RefundFacts {
    pub(super) patient_order_id: Uuid,
    pub(super) amount_idr: i64,
    pub(super) gateway_order_ref: String,
    pub(super) partner_id: Option<Uuid>,
}

/// Fakta refund `refund_id`; `None` bila tidak ada.
pub(super) async fn refund_facts(
    conn: &mut PgConnection,
    refund_id: Uuid,
) -> Result<Option<RefundFacts>, sqlx::Error> {
    sqlx::query_as!(
        RefundFacts,
        r#"SELECT r.patient_order_id, r.amount_idr, a.gateway_order_ref,
                  (SELECT o.partner_id FROM app.partner_obligation o
                    WHERE o.refund_id = r.id AND o.reverses_partner_obligation_id IS NULL
                      AND o.reissues_partner_obligation_id IS NULL) AS "partner_id?"
             FROM app.refund r JOIN app.payment_attempt a ON a.id = r.payment_attempt_id
            WHERE r.id = $1"#,
        refund_id,
    )
    .fetch_optional(conn)
    .await
}

/// Dana yang tidak menjadi pembayaran pesanan (RF-12/RF-13/RF-14) beserta refund-nya bila sudah ada.
pub(super) struct UnconfirmedReceiptRow {
    pub(super) receipt_id: Uuid,
    pub(super) attempt_id: Uuid,
    pub(super) patient_order_id: Uuid,
    pub(super) amount_received_idr: i64,
    pub(super) outcome: String,
    pub(super) refund_id: Option<Uuid>,
    pub(super) refund_status: Option<String>,
    pub(super) refund_updated_at: Option<OffsetDateTime>,
}

/// Penerimaan dana `receipt_id` selain `captured` beserta refund-nya (paling banyak satu, `uq_refund_payment_receipt_id`);
/// `None` bila tidak ada atau `captured`.
pub(super) async fn unconfirmed_receipt(
    conn: &mut PgConnection,
    receipt_id: Uuid,
) -> Result<Option<UnconfirmedReceiptRow>, sqlx::Error> {
    sqlx::query_as!(
        UnconfirmedReceiptRow,
        r#"SELECT p.id AS receipt_id, p.payment_attempt_id AS attempt_id, p.patient_order_id, p.amount_received_idr,
                  p.outcome, r.id AS "refund_id?", s.status AS "refund_status?",
                  s.updated_at AS "refund_updated_at?"
             FROM app.payment_receipt p
             LEFT JOIN app.refund r ON r.payment_receipt_id = p.id
             LEFT JOIN app.refund_state s ON s.refund_id = r.id
            WHERE p.id = $1 AND p.outcome <> 'captured'"#,
        receipt_id,
    )
    .fetch_optional(conn)
    .await
}

/// Penerimaan dana bernominal berbeda (`amount_mismatch`, RF-14) yang belum punya refund, paling lama dulu, paling
/// banyak `limit` (indeks parsial `ix_payment_receipt_outcome_created_at` + UQ refund per penerimaan).
pub(super) async fn amount_mismatch_without_refund(
    pool: &PgPool,
    limit: i64,
) -> Result<Vec<(Uuid, OffsetDateTime)>, sqlx::Error> {
    sqlx::query!(
        "SELECT p.id, p.received_at FROM app.payment_receipt p \
          WHERE p.outcome = 'amount_mismatch' \
            AND NOT EXISTS (SELECT 1 FROM app.refund r WHERE r.payment_receipt_id = p.id) \
          ORDER BY p.received_at, p.id LIMIT $1",
        limit,
    )
    .fetch_all(pool)
    .await
    .map(|rows| rows.into_iter().map(|r| (r.id, r.received_at)).collect())
}
