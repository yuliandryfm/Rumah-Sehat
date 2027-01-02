//! SQL modul `consultation` atas tabel miliknya saja (`consultation_session`, `consultation_attendance_event`; kelas T:
//! hanya `INSERT`, ADR-004).

use foundation::Uuid;
use sqlx::PgConnection;
use time::OffsetDateTime;

/// Baris baru `consultation_session` (DD A9.1).
pub(super) struct NewSessionRow<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) patient_order_id: Uuid,
    pub(super) health_worker_id: Uuid,
    pub(super) consultation_slot_id: Uuid,
    pub(super) consultation_mode: &'a str,
    pub(super) scheduled_start_at: OffsetDateTime,
    pub(super) scheduled_end_at: OffsetDateTime,
    pub(super) duration_minutes: i32,
    pub(super) chief_complaint_enc: Option<&'a [u8]>,
    pub(super) chat_data_key_id: Uuid,
    pub(super) clinical_data_key_id: Uuid,
}

pub(super) async fn insert_session(
    conn: &mut PgConnection,
    s: &NewSessionRow<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.consultation_session \
             (id, created_by, patient_order_id, order_kind, health_worker_id, consultation_slot_id, consultation_mode, \
              scheduled_start_at, scheduled_end_at, duration_minutes, chief_complaint_enc, chat_data_key_id, \
              clinical_data_key_id) \
         VALUES ($1, $2, $3, 'consultation', $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        s.id,
        s.created_by,
        s.patient_order_id,
        s.health_worker_id,
        s.consultation_slot_id,
        s.consultation_mode,
        s.scheduled_start_at,
        s.scheduled_end_at,
        s.duration_minutes,
        s.chief_complaint_enc,
        s.chat_data_key_id,
        s.clinical_data_key_id,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Sesi satu pesanan.
pub(super) struct SessionRow {
    pub(super) id: Uuid,
    pub(super) patient_order_id: Uuid,
    pub(super) health_worker_id: Uuid,
    pub(super) consultation_slot_id: Uuid,
    pub(super) consultation_mode: String,
    pub(super) scheduled_start_at: OffsetDateTime,
    pub(super) scheduled_end_at: OffsetDateTime,
    pub(super) duration_minutes: i32,
    pub(super) chief_complaint_enc: Option<Vec<u8>>,
    pub(super) chat_data_key_id: Uuid,
    pub(super) clinical_data_key_id: Uuid,
}

pub(super) async fn session_of_order(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<SessionRow>, sqlx::Error> {
    sqlx::query_as!(
        SessionRow,
        "SELECT id, patient_order_id, health_worker_id, consultation_slot_id, consultation_mode, scheduled_start_at, \
                scheduled_end_at, duration_minutes, chief_complaint_enc, chat_data_key_id, clinical_data_key_id \
           FROM app.consultation_session WHERE patient_order_id = $1",
        order_id,
    )
    .fetch_optional(conn)
    .await
}

/// Sesi pesanan `order_ids` (riwayat pasien US-310), urut ID pesanan.
pub(super) async fn sessions_of_orders(
    conn: &mut PgConnection,
    order_ids: &[Uuid],
) -> Result<Vec<SessionRow>, sqlx::Error> {
    sqlx::query_as!(
        SessionRow,
        "SELECT id, patient_order_id, health_worker_id, consultation_slot_id, consultation_mode, scheduled_start_at, \
                scheduled_end_at, duration_minutes, chief_complaint_enc, chat_data_key_id, clinical_data_key_id \
           FROM app.consultation_session WHERE patient_order_id = ANY($1) ORDER BY patient_order_id",
        order_ids,
    )
    .fetch_all(conn)
    .await
}

/// Keluhan awal terenkripsi satu sesi beserta DEK wadah chat-nya (salinan data pribadi subjek, TD-2360).
pub(super) struct ChiefComplaintRow {
    pub(super) id: Uuid,
    pub(super) patient_order_id: Uuid,
    pub(super) chief_complaint_enc: Vec<u8>,
    pub(super) chat_data_key_id: Uuid,
}

/// Sesi pesanan `order_ids` yang menyimpan keluhan awal, urut ID pesanan.
pub(super) async fn chief_complaints_of_orders(
    conn: &mut PgConnection,
    order_ids: &[Uuid],
) -> Result<Vec<ChiefComplaintRow>, sqlx::Error> {
    sqlx::query_as!(
        ChiefComplaintRow,
        r#"SELECT id, patient_order_id, chief_complaint_enc AS "chief_complaint_enc!", chat_data_key_id
             FROM app.consultation_session
            WHERE patient_order_id = ANY($1) AND chief_complaint_enc IS NOT NULL
            ORDER BY patient_order_id"#,
        order_ids,
    )
    .fetch_all(conn)
    .await
}

/// Kunci DEK sesi yang sudah berakhir pada `now`.
pub(super) struct EndedSessionKeys {
    pub(super) patient_order_id: Uuid,
    pub(super) chat_data_key_id: Uuid,
    pub(super) clinical_data_key_id: Uuid,
    pub(super) scheduled_end_at: OffsetDateTime,
}

/// Dari pesanan `order_ids`, sesi yang `scheduled_end_at <= now` (job acuan `consultation_unpaid`, ADR-038 butir 5).
pub(super) async fn ended_session_keys(
    conn: &mut PgConnection,
    order_ids: &[Uuid],
    now: OffsetDateTime,
) -> Result<Vec<EndedSessionKeys>, sqlx::Error> {
    sqlx::query_as!(
        EndedSessionKeys,
        "SELECT patient_order_id, chat_data_key_id, clinical_data_key_id, scheduled_end_at \
           FROM app.consultation_session \
          WHERE patient_order_id = ANY($1) AND scheduled_end_at <= $2 \
          ORDER BY patient_order_id",
        order_ids,
        now,
    )
    .fetch_all(conn)
    .await
}

/// Jadwal mulai satu sesi (pengingat jadwal US-1002).
pub(super) struct SessionStartRow {
    pub(super) patient_order_id: Uuid,
    pub(super) scheduled_start_at: OffsetDateTime,
}

/// Sesi sesudah kursor `(after_start, after_order)` dalam urutan `(scheduled_start_at, patient_order_id)` yang mulai
/// paling lambat `until`, paling banyak `limit` baris (indeks `ix_consultation_session_scheduled_start_at`).
pub(super) async fn sessions_starting_after(
    conn: &mut PgConnection,
    after_start: OffsetDateTime,
    after_order: Uuid,
    until: OffsetDateTime,
    limit: i64,
) -> Result<Vec<SessionStartRow>, sqlx::Error> {
    sqlx::query_as!(
        SessionStartRow,
        "SELECT patient_order_id, scheduled_start_at FROM app.consultation_session \
          WHERE scheduled_start_at >= $1 AND (scheduled_start_at, patient_order_id) > ($1, $2) \
            AND scheduled_start_at <= $3 \
          ORDER BY scheduled_start_at, patient_order_id \
          LIMIT $4",
        after_start,
        after_order,
        until,
        limit,
    )
    .fetch_all(conn)
    .await
}

/// Menulis kejadian `joined` peserta `participant_role` (akun `account_id`) di sesi `session_id` pada jam `at`, hanya bila
/// peran itu belum pernah bergabung di sesi ini (satu baris "bergabung pertama" per peran). `true` = baris baru ditulis.
/// Pemanggil wajib sudah mengunci pesanan sesi (`order_state FOR UPDATE`) di transaksinya, sehingga pemeriksaan dan
/// sisipan dua permintaan bersamaan tidak berselang.
pub(super) async fn insert_first_join(
    conn: &mut PgConnection,
    id: Uuid,
    session_id: Uuid,
    participant_role: &str,
    account_id: Uuid,
    at: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let n = sqlx::query!(
        "INSERT INTO app.consultation_attendance_event \
             (id, created_at, created_by, consultation_session_id, participant_role, account_id, event_type) \
         SELECT $1, $2, $3, $4, $5, $3, 'joined' \
          WHERE NOT EXISTS (SELECT 1 FROM app.consultation_attendance_event \
                             WHERE consultation_session_id = $4 AND participant_role = $5 AND event_type = 'joined')",
        id,
        at,
        account_id,
        session_id,
        participant_role,
    )
    .execute(conn)
    .await?
    .rows_affected();
    Ok(n == 1)
}

/// Waktu bergabung pertama satu peran di satu sesi.
pub(super) struct FirstJoinRow {
    pub(super) participant_role: String,
    pub(super) joined_at: OffsetDateTime,
}

/// Waktu bergabung pertama tiap peran di sesi `session_id` (DD A9.2: baris `joined` paling awal per peran).
pub(super) async fn first_joins(
    conn: &mut PgConnection,
    session_id: Uuid,
) -> Result<Vec<FirstJoinRow>, sqlx::Error> {
    sqlx::query_as!(
        FirstJoinRow,
        r#"SELECT participant_role, min(created_at) AS "joined_at!"
             FROM app.consultation_attendance_event
            WHERE consultation_session_id = $1 AND event_type = 'joined'
            GROUP BY participant_role
            ORDER BY participant_role"#,
        session_id,
    )
    .fetch_all(conn)
    .await
}

/// Satu kejadian kehadiran peran pasien untuk salinan data pribadi (US-1604 AC1).
pub(super) struct PatientAttendanceRow {
    pub(super) patient_order_id: Uuid,
    pub(super) event_type: String,
    pub(super) created_at: OffsetDateTime,
}

/// Kejadian kehadiran peran `patient` di sesi pesanan-pesanan `order_ids`, urut pesanan lalu waktu. Baris peran
/// `health_worker` tidak pernah dibaca. Kepemilikan pesanan diperiksa pemanggil.
pub(super) async fn patient_attendance_of_orders(
    conn: &mut PgConnection,
    order_ids: &[Uuid],
) -> Result<Vec<PatientAttendanceRow>, sqlx::Error> {
    sqlx::query_as!(
        PatientAttendanceRow,
        "SELECT s.patient_order_id, a.event_type, a.created_at \
           FROM app.consultation_attendance_event a \
           JOIN app.consultation_session s ON s.id = a.consultation_session_id \
          WHERE s.patient_order_id = ANY($1::uuid[]) AND a.participant_role = 'patient' \
          ORDER BY s.patient_order_id, a.created_at, a.id",
        order_ids,
    )
    .fetch_all(conn)
    .await
}

/// Dari pesanan `order_ids`, yang sesinya sudah mulai pada `now` (`scheduled_start_at <= now`), urut ID pesanan (calon
/// job ketidakhadiran US-307 dan "Selesai" US-305 AC4/US-306 AC3; keputusan diambil pemanggil di bawah kunci pesanan).
pub(super) async fn started_sessions(
    conn: &mut PgConnection,
    order_ids: &[Uuid],
    now: OffsetDateTime,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT s.patient_order_id FROM app.consultation_session s \
          WHERE s.patient_order_id = ANY($1::uuid[]) AND s.scheduled_start_at <= $2 \
          ORDER BY s.patient_order_id",
        order_ids,
        now,
    )
    .fetch_all(conn)
    .await
}
