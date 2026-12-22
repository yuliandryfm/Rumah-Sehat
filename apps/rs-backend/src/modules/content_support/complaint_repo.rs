//! Query sqlx atas tabel tiket keluhan milik modul `content_support` (DD A16): `complaint_ticket` (T),
//! `complaint_ticket_status_event` (R), `complaint_ticket_state` (P), `complaint_ticket_message` (T), dan
//! `complaint_ticket_forward` (T). Tabel T dan R hanya `INSERT` (ADR-004, ADR-008); status lewat
//! [`ComplaintStatusStore`] yang dijalankan pustaka `status-flow`. Semua waktu diisi pemanggil dari `Clock`
//! (KEPUTUSAN-562). Pesan galat database tidak dibawa (dapat memuat isi baris, TD-03).

use super::complaint_domain::{Actor, TicketStatus};
use foundation::{CorrelationId, Uuid};
use sqlx::{PgConnection, PgPool};
use status_flow::{Appended, Current, StatusStore, Step};
use time::OffsetDateTime;

/// Galat repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RepoError {
    /// Nomor tiket bentrok (`uq_complaint_ticket_ticket_number`): bangkitkan ulang (skema fisik §8).
    NumberTaken,
    /// Tiket sudah diteruskan ke rekanan itu (`uq_ct_forward_complaint_ticket_id_partner_id`).
    AlreadyForwarded,
    /// Data tersimpan tidak sesuai kode yang dikenal (CHECK seharusnya mencegah).
    Corrupt,
    /// PostgreSQL tidak terjangkau atau kehabisan koneksi (503).
    Unavailable,
    /// Galat database lain (500).
    Database,
}

pub(super) fn map_db(e: sqlx::Error) -> RepoError {
    if matches!(
        e,
        sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Io(_)
    ) {
        return RepoError::Unavailable;
    }
    match e
        .as_database_error()
        .and_then(|d| d.constraint().map(str::to_owned))
        .as_deref()
    {
        Some("uq_complaint_ticket_ticket_number") => RepoError::NumberTaken,
        Some("uq_ct_forward_complaint_ticket_id_partner_id") => RepoError::AlreadyForwarded,
        _ => RepoError::Database,
    }
}

/// Kepala tiket beserta status terkininya.
pub(super) struct TicketHeader {
    pub(super) id: Uuid,
    pub(super) ticket_number: String,
    pub(super) category: String,
    pub(super) patient_id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) data_key_id: Uuid,
    /// Pesanan terkait (US-1103 AC1, opsional); milik pasien yang sama, diperiksa saat tiket dibuat.
    pub(super) patient_order_id: Option<Uuid>,
    pub(super) status: String,
    /// Waktu masuk ke status terkini (untuk Selesai: waktu penutupan).
    pub(super) status_since: OffsetDateTime,
}

/// Tiket milik pasien `patient_id` (pasien akun pemanggil, dari modul profile). ID yang tidak ada dan milik
/// pasien lain memakai query yang sama dan menghasilkan `None` yang tidak dapat dibedakan (KU-03).
pub(super) async fn owned_ticket(
    pool: &PgPool,
    ticket_id: Uuid,
    patient_id: Uuid,
) -> Result<Option<TicketHeader>, RepoError> {
    sqlx::query_as!(
        TicketHeader,
        "SELECT t.id, t.ticket_number, t.category, t.patient_id, t.created_at, t.data_key_id, \
                t.patient_order_id, s.status, s.updated_at AS status_since \
         FROM app.complaint_ticket t \
         JOIN app.complaint_ticket_state s ON s.complaint_ticket_id = t.id \
         WHERE t.id = $1 AND t.patient_id = $2",
        ticket_id,
        patient_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Tiket menurut ID tanpa batas kepemilikan (hanya untuk jalur Layanan Pelanggan yang sudah berkebijakan).
pub(super) async fn any_ticket(
    pool: &PgPool,
    ticket_id: Uuid,
) -> Result<Option<TicketHeader>, RepoError> {
    sqlx::query_as!(
        TicketHeader,
        "SELECT t.id, t.ticket_number, t.category, t.patient_id, t.created_at, t.data_key_id, \
                t.patient_order_id, s.status, s.updated_at AS status_since \
         FROM app.complaint_ticket t \
         JOIN app.complaint_ticket_state s ON s.complaint_ticket_id = t.id \
         WHERE t.id = $1",
        ticket_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Tiket milik pasien, terbaru lebih dulu, setelah `after` (ID tiket terakhir halaman sebelumnya). Cursor yang
/// bukan tiket milik pasien yang sama menghasilkan halaman kosong (tidak membocorkan urutan tiket orang lain).
pub(super) async fn owned_tickets(
    pool: &PgPool,
    patient_id: Uuid,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<TicketHeader>, RepoError> {
    sqlx::query_as!(
        TicketHeader,
        "SELECT t.id, t.ticket_number, t.category, t.patient_id, t.created_at, t.data_key_id, \
                t.patient_order_id, s.status, s.updated_at AS status_since \
         FROM app.complaint_ticket t \
         JOIN app.complaint_ticket_state s ON s.complaint_ticket_id = t.id \
         WHERE t.patient_id = $1 \
           AND ($2::uuid IS NULL OR (t.created_at, t.id) < \
                (SELECT c.created_at, c.id FROM app.complaint_ticket c \
                 WHERE c.id = $2 AND c.patient_id = $1)) \
         ORDER BY t.created_at DESC, t.id DESC \
         LIMIT $3",
        patient_id,
        after,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Posisi cursor antrean: nilai `(updated_at, complaint_ticket_id)` baris terakhir halaman sebelumnya, bukan ID
/// yang dibaca ulang (status baris itu dapat berubah di antara dua permintaan, KEPUTUSAN-569).
pub(super) type QueuePosition = (OffsetDateTime, Uuid);

/// Awal antrean: lebih awal dari baris mana pun (jam server tidak mungkin sebelum 1970) dan UUID nol, sehingga
/// perbandingan baris tidak memerlukan `OR` pada parameter (dapat memakai index).
fn queue_start() -> QueuePosition {
    (OffsetDateTime::UNIX_EPOCH, Uuid::nil())
}

/// Antrean bawaan Layanan Pelanggan (US-1104 AC1): semua tiket yang belum Selesai, urut dari yang terlama menurut
/// waktu masuk status terkini (`ix_ct_state_open_updated_at_id`), lalu ID, setelah posisi `after`.
pub(super) async fn staff_queue_open(
    pool: &PgPool,
    after: Option<QueuePosition>,
    limit: i64,
) -> Result<Vec<TicketHeader>, RepoError> {
    let (at, id) = after.unwrap_or_else(queue_start);
    sqlx::query_as!(
        TicketHeader,
        "SELECT t.id, t.ticket_number, t.category, t.patient_id, t.created_at, t.data_key_id, \
                t.patient_order_id, s.status, s.updated_at AS status_since \
         FROM app.complaint_ticket_state s \
         JOIN app.complaint_ticket t ON t.id = s.complaint_ticket_id \
         WHERE s.status <> 'closed' AND (s.updated_at, s.complaint_ticket_id) > ($1, $2) \
         ORDER BY s.updated_at, s.complaint_ticket_id \
         LIMIT $3",
        at,
        id,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Antrean satu status (`ix_ct_state_status_updated_at_id`), urutan dan cursor sama dengan [`staff_queue_open`].
pub(super) async fn staff_queue_by_status(
    pool: &PgPool,
    status: &str,
    after: Option<QueuePosition>,
    limit: i64,
) -> Result<Vec<TicketHeader>, RepoError> {
    let (at, id) = after.unwrap_or_else(queue_start);
    sqlx::query_as!(
        TicketHeader,
        "SELECT t.id, t.ticket_number, t.category, t.patient_id, t.created_at, t.data_key_id, \
                t.patient_order_id, s.status, s.updated_at AS status_since \
         FROM app.complaint_ticket_state s \
         JOIN app.complaint_ticket t ON t.id = s.complaint_ticket_id \
         WHERE s.status = $1 AND (s.updated_at, s.complaint_ticket_id) > ($2, $3) \
         ORDER BY s.updated_at, s.complaint_ticket_id \
         LIMIT $4",
        status,
        at,
        id,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Jumlah tiket pasien yang belum Selesai (batas tiket terbuka per pasien).
pub(super) async fn open_ticket_count(pool: &PgPool, patient_id: Uuid) -> Result<i64, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.complaint_ticket t
           JOIN app.complaint_ticket_state s ON s.complaint_ticket_id = t.id
           WHERE t.patient_id = $1 AND s.status <> 'closed'"#,
        patient_id,
    )
    .fetch_one(pool)
    .await
    .map_err(map_db)
}

/// Jumlah pesan satu tiket di satu sisi (batas teknis pesan per tiket): `patient_side` = pesan pasien, selain itu
/// pesan staf (balasan, catatan penerusan, catatan tanggapan rekanan). Dibaca di transaksi yang sudah mengunci
/// proyeksi. Dua sisi dihitung terpisah supaya pasien yang memenuhi batasnya tidak menghalangi staf.
pub(super) async fn message_count(
    conn: &mut PgConnection,
    ticket_id: Uuid,
    patient_side: bool,
) -> Result<i64, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.complaint_ticket_message
           WHERE complaint_ticket_id = $1 AND (author_type = 'patient') = $2"#,
        ticket_id,
        patient_side,
    )
    .fetch_one(conn)
    .await
    .map_err(map_db)
}

pub(super) struct NewTicket<'a> {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) created_by: Uuid,
    pub(super) ticket_number: &'a str,
    pub(super) patient_id: Uuid,
    pub(super) category: &'a str,
    pub(super) data_key_id: Uuid,
    pub(super) patient_order_id: Option<Uuid>,
}

pub(super) async fn insert_ticket(
    conn: &mut PgConnection,
    t: &NewTicket<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.complaint_ticket \
             (id, created_at, created_by, ticket_number, patient_id, category, data_key_id, patient_order_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        t.id,
        t.created_at,
        t.created_by,
        t.ticket_number,
        t.patient_id,
        t.category,
        t.data_key_id,
        t.patient_order_id,
    )
    .execute(conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

pub(super) struct NewMessage<'a> {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) ticket_id: Uuid,
    pub(super) author_type: &'a str,
    pub(super) author_account_id: Uuid,
    pub(super) body_enc: &'a [u8],
    pub(super) visible_to_partner: bool,
    pub(super) data_key_id: Uuid,
}

pub(super) async fn insert_message(
    conn: &mut PgConnection,
    m: &NewMessage<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.complaint_ticket_message \
             (id, created_at, created_by, complaint_ticket_id, author_type, author_account_id, body_enc, \
              visible_to_partner, data_key_id) \
         VALUES ($1, $2, $3, $4, $5, $3, $6, $7, $8)",
        m.id,
        m.created_at,
        m.author_account_id,
        m.ticket_id,
        m.author_type,
        m.body_enc,
        m.visible_to_partner,
        m.data_key_id,
    )
    .execute(conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Satu pesan tersimpan (isi masih terenkripsi).
pub(super) struct MessageRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) author_type: String,
    pub(super) visible_to_partner: bool,
    pub(super) body_enc: Vec<u8>,
}

/// Pesan tiket urut waktu. Untuk pasien (`for_patient`): pesannya sendiri dan balasan Layanan Pelanggan yang
/// bukan catatan untuk rekanan; catatan penerusan dan catatan tanggapan rekanan tidak tampil ke pasien. `cap` =
/// batas teknis pesan per tiket (penulisan menolak melewatinya, jadi respons terbatas).
pub(super) async fn messages(
    pool: &PgPool,
    ticket_id: Uuid,
    for_patient: bool,
    cap: i64,
) -> Result<Vec<MessageRow>, RepoError> {
    sqlx::query_as!(
        MessageRow,
        "SELECT id, created_at, author_type, visible_to_partner, body_enc \
         FROM app.complaint_ticket_message \
         WHERE complaint_ticket_id = $1 \
           AND (NOT $2::bool OR author_type = 'patient' \
                OR (author_type = 'rs_admin' AND NOT visible_to_partner)) \
         ORDER BY created_at, id \
         LIMIT $3",
        ticket_id,
        for_patient,
        cap,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Status terkini yang dikunci (`FOR UPDATE` pada proyeksi, satu-satunya baris tiket yang boleh di-UPDATE):
/// balasan, perubahan status, dan penerusan atas tiket yang sama berjalan berurutan.
pub(super) struct LockedState {
    pub(super) status: String,
    pub(super) updated_at: OffsetDateTime,
}

pub(super) async fn lock_state(
    conn: &mut PgConnection,
    ticket_id: Uuid,
) -> Result<Option<LockedState>, RepoError> {
    sqlx::query_as!(
        LockedState,
        "SELECT status, updated_at FROM app.complaint_ticket_state \
         WHERE complaint_ticket_id = $1 FOR UPDATE",
        ticket_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Satu baris riwayat status (tanpa catatan terenkripsi, yang belum dipakai).
pub(super) struct EventRow {
    pub(super) version: i32,
    pub(super) from_status: Option<String>,
    pub(super) to_status: String,
    pub(super) actor_type: String,
    pub(super) created_at: OffsetDateTime,
}

pub(super) async fn status_events(
    pool: &PgPool,
    ticket_id: Uuid,
) -> Result<Vec<EventRow>, RepoError> {
    sqlx::query_as!(
        EventRow,
        "SELECT version, from_status, to_status, actor_type, created_at \
         FROM app.complaint_ticket_status_event \
         WHERE complaint_ticket_id = $1 ORDER BY version",
        ticket_id,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Satu penerusan ke rekanan.
pub(super) struct ForwardRow {
    pub(super) partner_id: Uuid,
    pub(super) created_at: OffsetDateTime,
}

pub(super) async fn forwards(pool: &PgPool, ticket_id: Uuid) -> Result<Vec<ForwardRow>, RepoError> {
    sqlx::query_as!(
        ForwardRow,
        "SELECT partner_id, created_at FROM app.complaint_ticket_forward \
         WHERE complaint_ticket_id = $1 ORDER BY created_at, id",
        ticket_id,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

pub(super) async fn has_forward(
    conn: &mut PgConnection,
    ticket_id: Uuid,
) -> Result<bool, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.complaint_ticket_forward
                          WHERE complaint_ticket_id = $1) AS "exists!""#,
        ticket_id,
    )
    .fetch_one(conn)
    .await
    .map_err(map_db)
}

pub(super) async fn insert_forward(
    conn: &mut PgConnection,
    id: Uuid,
    created_at: OffsetDateTime,
    created_by: Uuid,
    ticket_id: Uuid,
    partner_id: Uuid,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.complaint_ticket_forward \
             (id, created_at, created_by, complaint_ticket_id, partner_id) \
         VALUES ($1, $2, $3, $4, $5)",
        id,
        created_at,
        created_by,
        ticket_id,
        partner_id,
    )
    .execute(conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Satu lampiran foto (A16.5) di transaksi pemanggil, bersama pesan yang dilampirinya.
pub(super) async fn insert_attachment(
    conn: &mut PgConnection,
    id: Uuid,
    created_at: OffsetDateTime,
    created_by: Uuid,
    message_id: Uuid,
    file_id: Uuid,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.complaint_ticket_attachment \
             (id, created_at, created_by, complaint_ticket_message_id, file_id) \
         VALUES ($1, $2, $3, $4, $5)",
        id,
        created_at,
        created_by,
        message_id,
        file_id,
    )
    .execute(conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Satu lampiran tersimpan: ID lampiran dan pesannya.
pub(super) struct AttachmentRow {
    pub(super) id: Uuid,
    pub(super) message_id: Uuid,
}

/// Lampiran semua pesan satu tiket, urut waktu lalu ID (index `ix_ct_attachment_complaint_ticket_message_id`
/// lewat pesan tiket).
pub(super) async fn attachments(
    pool: &PgPool,
    ticket_id: Uuid,
) -> Result<Vec<AttachmentRow>, RepoError> {
    sqlx::query_as!(
        AttachmentRow,
        "SELECT a.id, a.complaint_ticket_message_id AS message_id \
         FROM app.complaint_ticket_attachment a \
         JOIN app.complaint_ticket_message m ON m.id = a.complaint_ticket_message_id \
         WHERE m.complaint_ticket_id = $1 \
         ORDER BY a.created_at, a.id",
        ticket_id,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Berkas satu lampiran yang benar-benar milik tiket `ticket_id` (lampiran tiket lain = `None`, KU-03).
pub(super) async fn attachment_file(
    pool: &PgPool,
    ticket_id: Uuid,
    attachment_id: Uuid,
) -> Result<Option<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT a.file_id \
         FROM app.complaint_ticket_attachment a \
         JOIN app.complaint_ticket_message m ON m.id = a.complaint_ticket_message_id \
         WHERE a.id = $1 AND m.complaint_ticket_id = $2",
        attachment_id,
        ticket_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Keterangan satu event status yang akan ditulis.
pub(super) struct EventDetails {
    pub(super) event_id: Uuid,
    pub(super) actor: Actor,
    pub(super) actor_account_id: Uuid,
    pub(super) correlation_id: CorrelationId,
    /// Waktu dari `Clock` untuk `created_at` event dan `updated_at` proyeksi.
    pub(super) at: OffsetDateTime,
}

/// [`StatusStore`] satu tiket di transaksi pemanggil (jalur tulis ADR-008 butir 2).
pub(super) struct ComplaintStatusStore<'c> {
    pub(super) conn: &'c mut PgConnection,
    pub(super) ticket_id: Uuid,
    pub(super) details: EventDetails,
}

impl StatusStore<TicketStatus> for ComplaintStatusStore<'_> {
    type Error = RepoError;

    async fn current(&mut self) -> Result<Option<Current<TicketStatus>>, RepoError> {
        let row = sqlx::query!(
            "SELECT status, version FROM app.complaint_ticket_state WHERE complaint_ticket_id = $1",
            self.ticket_id,
        )
        .fetch_optional(&mut *self.conn)
        .await
        .map_err(map_db)?;
        row.map(|r| {
            Ok(Current {
                status: TicketStatus::parse(&r.status).ok_or(RepoError::Corrupt)?,
                version: r.version,
            })
        })
        .transpose()
    }

    async fn append(&mut self, step: Step<TicketStatus>) -> Result<Appended, RepoError> {
        // AB-36: versi yang sudah dipakai transaksi lain tidak disisipkan (tanpa galat yang membatalkan
        // transaksi); pustaka status-flow lalu mengevaluasi ulang dari status baru.
        let n = sqlx::query!(
            "INSERT INTO app.complaint_ticket_status_event \
                 (id, complaint_ticket_id, version, from_status, to_status, actor_type, actor_account_id, \
                  correlation_id, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
             ON CONFLICT ON CONSTRAINT uq_ct_status_event_complaint_ticket_id_version DO NOTHING",
            self.details.event_id,
            self.ticket_id,
            step.version,
            step.from.map(TicketStatus::as_str),
            step.to.as_str(),
            self.details.actor.actor_type(),
            self.details.actor_account_id,
            self.details.correlation_id.as_uuid(),
            self.details.at,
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

    async fn project(&mut self, step: Step<TicketStatus>) -> Result<bool, RepoError> {
        let n = if step.version == 1 {
            sqlx::query!(
                "INSERT INTO app.complaint_ticket_state \
                     (complaint_ticket_id, status, version, updated_at) VALUES ($1, $2, 1, $3)",
                self.ticket_id,
                step.to.as_str(),
                self.details.at,
            )
            .execute(&mut *self.conn)
            .await
        } else {
            sqlx::query!(
                "UPDATE app.complaint_ticket_state \
                 SET status = $2, version = $3, updated_at = $4 \
                 WHERE complaint_ticket_id = $1 AND version = $3 - 1",
                self.ticket_id,
                step.to.as_str(),
                step.version,
                self.details.at,
            )
            .execute(&mut *self.conn)
            .await
        }
        .map_err(map_db)?
        .rows_affected();
        Ok(n == 1)
    }
}
