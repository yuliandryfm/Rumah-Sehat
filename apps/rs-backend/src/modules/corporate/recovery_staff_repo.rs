//! Query sqlx jalur petugas (backoffice) dan worker pemulihan akses HR (A32-T13b bagian 3; rancangan §3.3, §3.5,
//! §3.6, §4; KEPUTUSAN-931, -942, -951): baca antrean dan detail, keanggotaan dan perusahaan terkunci, verifikasi,
//! pembukaan bukti kewenangan (`proof_view`), persetujuan, dan eksekusi. Tabel T hanya `INSERT` (ADR-004); status
//! lewat `RecoveryStatusStore` (`recovery_repo`). Semua tabel milik modul `corporate` (`module-tables.toml`); data
//! akun dibaca lewat `identity::api`. Urutan kunci (KEPUTUSAN-934, -955): keanggotaan pemohon (`FOR SHARE`), lalu
//! keanggotaan saksi J1 (`FOR SHARE`), lalu perusahaan (`FOR NO KEY UPDATE`), lalu proyeksi permintaan
//! (`FOR UPDATE`), lalu baris job.

use super::recovery_repo::{RepoError, map_db};
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Satu baris antrean petugas.
pub(super) struct QueueRow {
    pub(super) request_id: Uuid,
    pub(super) status: String,
    pub(super) updated_at: OffsetDateTime,
    pub(super) created_at: OffsetDateTime,
    pub(super) channel: String,
    pub(super) hr_account_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) legal_name: String,
    pub(super) last_reason_code: Option<String>,
}

/// Antrean `(updated_at, request_id)` naik, opsional per status, mulai sesudah kursor. `reason_codes` (TD-251,
/// KEPUTUSAN-1044): bila `Some`, hanya permintaan yang kode alasan riwayat status TERAKHIR-nya ada di daftar itu
/// (subquery yang sama dengan kolom `last_reason_code`, jadi saringan dan nilai yang ditampilkan selalu sama).
pub(super) async fn staff_queue(
    conn: &mut PgConnection,
    status: Option<&str>,
    reason_codes: Option<&[String]>,
    after: Option<(OffsetDateTime, Uuid)>,
    limit: i64,
) -> Result<Vec<QueueRow>, RepoError> {
    let (after_at, after_id) = after.map_or((None, None), |(t, i)| (Some(t), Some(i)));
    sqlx::query_as!(
        QueueRow,
        "SELECT q.request_id AS \"request_id!\", q.status AS \"status!\", q.updated_at AS \"updated_at!\", \
                q.created_at AS \"created_at!\", q.channel AS \"channel!\", q.hr_account_id AS \"hr_account_id!\", \
                q.corporate_client_id AS \"corporate_client_id!\", q.legal_name AS \"legal_name!\", \
                q.last_reason_code \
           FROM (SELECT s.request_id, s.status, s.updated_at, r.created_at, r.channel, s.hr_account_id, \
                        s.corporate_client_id, c.legal_name, \
                        (SELECT e.reason_code FROM app.corporate_access_recovery_request_status_event e \
                          WHERE e.request_id = s.request_id ORDER BY e.version DESC LIMIT 1) AS last_reason_code \
                   FROM app.corporate_access_recovery_request_state s \
                   JOIN app.corporate_access_recovery_request r ON r.id = s.request_id \
                   JOIN app.corporate_client c ON c.id = s.corporate_client_id \
                  WHERE ($1::text IS NULL OR s.status = $1) \
                    AND ($2::timestamptz IS NULL OR (s.updated_at, s.request_id) > ($2, $3::uuid))) q \
          WHERE ($5::text[] IS NULL OR q.last_reason_code = ANY($5)) \
          ORDER BY q.updated_at, q.request_id \
          LIMIT $4",
        status,
        after_at,
        after_id,
        limit,
        reason_codes,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(map_db)
}

/// Angka antrean petugas untuk Beranda staf (CR-055): permintaan yang menunggu tindakan petugas, per tahap.
/// Waktu tunggu = `updated_at` proyeksi (waktu masuk status sekarang), kunci urutan yang sama dengan [`staff_queue`].
pub(super) struct StaffQueueStatsRow {
    /// Baru atau diambil, menunggu Layanan Pelanggan (catat, ambil, verifikasi).
    pub(super) intake: i64,
    pub(super) intake_oldest: Option<OffsetDateTime>,
    /// Hanya `new` (belum diambil; isi tab "Baru"), bagian dari `intake`.
    pub(super) fresh: i64,
    pub(super) fresh_oldest: Option<OffsetDateTime>,
    /// Terverifikasi, menunggu keputusan Verifikator.
    pub(super) approval: i64,
    pub(super) approval_oldest: Option<OffsetDateTime>,
}

/// Dilayani `ix_car_state_status_updated_at_request_id`.
pub(super) async fn staff_queue_stats(pool: &PgPool) -> Result<StaffQueueStatsRow, sqlx::Error> {
    sqlx::query_as!(
        StaffQueueStatsRow,
        r#"SELECT (count(*) FILTER (WHERE s.status IN ('new', 'awaiting_verification')))::bigint AS "intake!",
                  min(s.updated_at) FILTER (WHERE s.status IN ('new', 'awaiting_verification')) AS intake_oldest,
                  (count(*) FILTER (WHERE s.status = 'new'))::bigint AS "fresh!",
                  min(s.updated_at) FILTER (WHERE s.status = 'new') AS fresh_oldest,
                  (count(*) FILTER (WHERE s.status = 'verified'))::bigint AS "approval!",
                  min(s.updated_at) FILTER (WHERE s.status = 'verified') AS approval_oldest
           FROM app.corporate_access_recovery_request_state s
           WHERE s.status IN ('new', 'awaiting_verification', 'verified')"#,
    )
    .fetch_one(pool)
    .await
}

/// Satu hari dalam jendela hitungan keputusan: `day` = indeks hari sejak `from`.
pub(super) struct DecisionDayRow {
    pub(super) day: i32,
    pub(super) n: i64,
}

/// Keputusan Verifikator `actor` atas permintaan pemulihan (setujui, tolak, tutup sebagai penyalahgunaan) pada
/// `[from, to)`, per 24 jam sejak `from` (tengah malam WIB). Pembatalan oleh petugas bukan keputusan dan tidak
/// dihitung. Volume kecil (riwayat status pemulihan akses).
pub(super) async fn verifier_decisions_per_day(
    pool: &PgPool,
    actor: Uuid,
    from: OffsetDateTime,
    to: OffsetDateTime,
) -> Result<Vec<DecisionDayRow>, sqlx::Error> {
    sqlx::query_as!(
        DecisionDayRow,
        r#"SELECT floor(extract(epoch FROM (e.created_at - $2)) / 86400)::int AS "day!",
                  count(*)::bigint AS "n!"
           FROM app.corporate_access_recovery_request_status_event e
           WHERE e.actor_account_id = $1 AND e.actor_type = 'rs_admin'
             AND e.to_status IN ('approved', 'rejected', 'closed_abuse')
             AND e.created_at >= $2 AND e.created_at < $3
           GROUP BY 1"#,
        actor,
        from,
        to,
    )
    .fetch_all(pool)
    .await
}

/// Baris permintaan beserta status terkini (tanpa kunci).
pub(super) struct RequestRow {
    pub(super) created_at: OffsetDateTime,
    /// Jam server saat disisipkan (KEPUTUSAN-966); `None` hanya untuk permintaan sebelum migrasi 20261205400000.
    pub(super) recorded_at: Option<OffsetDateTime>,
    pub(super) created_by: Option<Uuid>,
    pub(super) corporate_client_id: Uuid,
    pub(super) hr_account_id: Uuid,
    pub(super) corporate_member_id: Uuid,
    pub(super) channel: String,
    pub(super) reason_code: String,
    pub(super) requester_name_enc: Vec<u8>,
    pub(super) note_enc: Option<Vec<u8>>,
    pub(super) data_key_id: Uuid,
    pub(super) status: String,
    pub(super) verification_id: Option<Uuid>,
}

pub(super) async fn request_row(
    conn: &mut PgConnection,
    request_id: Uuid,
) -> Result<Option<RequestRow>, RepoError> {
    sqlx::query_as!(
        RequestRow,
        "SELECT r.created_at, r.recorded_at, r.created_by, r.corporate_client_id, r.hr_account_id, r.corporate_member_id, \
                r.channel, r.reason_code, r.requester_name_enc, r.note_enc, r.data_key_id, s.status, \
                s.verification_id \
           FROM app.corporate_access_recovery_request r \
           JOIN app.corporate_access_recovery_request_state s ON s.request_id = r.id \
          WHERE r.id = $1",
        request_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Fakta perusahaan untuk J3 dan detail: nama, nomor kantor, asal, pendaftar.
pub(super) struct ClientFacts {
    pub(super) legal_name: String,
    pub(super) office_phone: String,
    pub(super) origin: String,
    pub(super) created_by: Option<Uuid>,
}

pub(super) async fn client_facts(
    conn: &mut PgConnection,
    client_id: Uuid,
) -> Result<Option<ClientFacts>, RepoError> {
    sqlx::query_as!(
        ClientFacts,
        "SELECT legal_name, office_phone, origin, created_by FROM app.corporate_client \
          WHERE id = $1 AND deleted_at IS NULL",
        client_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Keanggotaan aktif `member_id`, dikunci `FOR SHARE` (tidak dapat dicabut sampai transaksi selesai).
pub(super) struct LockedMember {
    pub(super) account_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    /// Jam server saat disisipkan (KEPUTUSAN-966).
    pub(super) recorded_at: OffsetDateTime,
}

pub(super) async fn lock_member(
    conn: &mut PgConnection,
    member_id: Uuid,
) -> Result<Option<LockedMember>, RepoError> {
    sqlx::query_as!(
        LockedMember,
        "SELECT account_id, corporate_client_id, recorded_at FROM app.corporate_member \
          WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
        member_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Akun keanggotaan aktif perusahaan selain `except` (dihitung apa adanya untuk J3 (i), KEPUTUSAN-905).
pub(super) async fn member_accounts(
    conn: &mut PgConnection,
    client_id: Uuid,
    except: Uuid,
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT account_id FROM app.corporate_member \
          WHERE corporate_client_id = $1 AND deleted_at IS NULL AND account_id <> $2 ORDER BY account_id",
        client_id,
        except,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(map_db)
}

/// Jawaban rekan satu permintaan.
pub(super) struct PeerRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) hr_account_id: Uuid,
    pub(super) corporate_member_id: Uuid,
    pub(super) response: String,
}

pub(super) async fn peer_rows(
    conn: &mut PgConnection,
    request_id: Uuid,
) -> Result<Vec<PeerRow>, RepoError> {
    sqlx::query_as!(
        PeerRow,
        "SELECT id, created_at, hr_account_id, corporate_member_id, response \
           FROM app.corporate_access_recovery_peer_response WHERE request_id = $1 ORDER BY created_at, id",
        request_id,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(map_db)
}

/// Verifikasi satu permintaan.
pub(super) struct VerificationRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) verified_by: Uuid,
    pub(super) route: String,
    pub(super) outcome: String,
    pub(super) peer_response_id: Option<Uuid>,
    pub(super) contact_name_enc: Option<Vec<u8>>,
    pub(super) note_enc: Option<Vec<u8>>,
}

pub(super) async fn verification_rows(
    conn: &mut PgConnection,
    request_id: Uuid,
) -> Result<Vec<VerificationRow>, RepoError> {
    sqlx::query_as!(
        VerificationRow,
        "SELECT id, created_at, verified_by, route, outcome, peer_response_id, contact_name_enc, note_enc \
           FROM app.corporate_access_recovery_verification WHERE request_id = $1 ORDER BY created_at, id",
        request_id,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(map_db)
}

/// Baris verifikasi baru.
pub(super) struct NewVerification<'a> {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) request_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) requester_account_id: Uuid,
    pub(super) request_created_by: Option<Uuid>,
    pub(super) verified_by: Uuid,
    pub(super) route: &'a str,
    pub(super) outcome: &'a str,
    pub(super) peer_response_id: Option<Uuid>,
    pub(super) office_phone_called: bool,
    pub(super) requester_confirmed_in_person: bool,
    pub(super) contact_name_enc: Option<&'a [u8]>,
    pub(super) note_enc: Option<&'a [u8]>,
    pub(super) data_key_id: Uuid,
}

/// Menyisipkan verifikasi; `request_created_by_key` = pencatat atau UUID nol (pola kolom permintaan).
pub(super) async fn insert_verification(
    conn: &mut PgConnection,
    v: &NewVerification<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.corporate_access_recovery_verification \
             (id, created_at, request_id, corporate_client_id, requester_account_id, request_created_by_key, \
              verified_by, route, outcome, peer_response_id, peer_response, office_phone_called, \
              requester_confirmed_in_person, contact_name_enc, note_enc, data_key_id) \
         VALUES ($1, $2, $3, $4, $5, coalesce($6, '00000000-0000-0000-0000-000000000000'::uuid), $7, $8, $9, $10, \
                 CASE WHEN $10::uuid IS NULL THEN NULL ELSE 'confirm' END, $11, $12, $13, $14, $15)",
        v.id,
        v.created_at,
        v.request_id,
        v.corporate_client_id,
        v.requester_account_id,
        v.request_created_by,
        v.verified_by,
        v.route,
        v.outcome,
        v.peer_response_id,
        v.office_phone_called,
        v.requester_confirmed_in_person,
        v.contact_name_enc,
        v.note_enc,
        v.data_key_id,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Apakah nomor kantor perusahaan diubah sejak `since`: lewat koreksi pengajuan ulang (`corporate_client_correction`,
/// KEPUTUSAN-918) atau langsung oleh Super Admin HR (`corporate_client_contact_change`, CR-054 P2), masing-masing baris
/// dengan `previous_office_phone`.
pub(super) async fn office_phone_changed_since(
    conn: &mut PgConnection,
    client_id: Uuid,
    since: OffsetDateTime,
) -> Result<bool, RepoError> {
    let n = sqlx::query_scalar!(
        "SELECT (SELECT count(*) FROM app.corporate_client_correction \
                  WHERE corporate_client_id = $1 AND previous_office_phone IS NOT NULL AND created_at > $2) \
              + (SELECT count(*) FROM app.corporate_client_contact_change \
                  WHERE corporate_client_id = $1 AND previous_office_phone IS NOT NULL AND created_at > $2) \
              AS \"n!\"",
        client_id,
        since,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(n > 0)
}

/// Dokumen bukti kewenangan aktif perusahaan (ID dokumen, berkas).
pub(super) struct ProofDocument {
    pub(super) id: Uuid,
    pub(super) stored_file_id: Uuid,
}

pub(super) async fn authority_proof(
    conn: &mut PgConnection,
    client_id: Uuid,
) -> Result<Option<ProofDocument>, RepoError> {
    sqlx::query_as!(
        ProofDocument,
        "SELECT id, stored_file_id FROM app.corporate_client_document \
          WHERE corporate_client_id = $1 AND document_kind = 'authority_proof' AND deleted_at IS NULL \
          ORDER BY created_at DESC, id DESC LIMIT 1",
        client_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Mengunci dokumen `document_id` (`FOR SHARE`) bila masih bukti kewenangan aktif milik `client_id` dan berkasnya
/// `stored_file_id` (rancangan R3.2; review keamanan 16e605c: `proof_view` terikat ke berkas bukti perusahaan
/// pemohon).
pub(super) async fn lock_authority_proof(
    conn: &mut PgConnection,
    document_id: Uuid,
    client_id: Uuid,
    stored_file_id: Uuid,
) -> Result<bool, RepoError> {
    let found = sqlx::query_scalar!(
        "SELECT id FROM app.corporate_client_document \
          WHERE id = $1 AND corporate_client_id = $2 AND stored_file_id = $3 \
            AND document_kind = 'authority_proof' AND deleted_at IS NULL FOR SHARE",
        document_id,
        client_id,
        stored_file_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(found.is_some())
}

pub(super) async fn insert_proof_view(
    conn: &mut PgConnection,
    id: Uuid,
    created_at: OffsetDateTime,
    request_id: Uuid,
    client_id: Uuid,
    viewed_by: Uuid,
    document_id: Uuid,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.corporate_access_recovery_proof_view \
             (id, created_at, request_id, corporate_client_id, viewed_by, corporate_client_document_id) \
         VALUES ($1, $2, $3, $4, $5, $6)",
        id,
        created_at,
        request_id,
        client_id,
        viewed_by,
        document_id,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Pembukaan bukti terakhir oleh `viewer` untuk permintaan, tidak lebih awal dari `since` (rancangan R2.7).
pub(super) async fn proof_view_since(
    conn: &mut PgConnection,
    request_id: Uuid,
    viewer: Uuid,
    since: OffsetDateTime,
) -> Result<Option<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT id FROM app.corporate_access_recovery_proof_view \
          WHERE request_id = $1 AND viewed_by = $2 AND created_at >= $3 ORDER BY created_at DESC, id DESC LIMIT 1",
        request_id,
        viewer,
        since,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Baris persetujuan baru.
pub(super) struct NewApproval {
    pub(super) id: Uuid,
    pub(super) request_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) requester_account_id: Uuid,
    pub(super) request_created_by: Option<Uuid>,
    pub(super) verification_id: Uuid,
    pub(super) verified_by: Uuid,
    pub(super) route: String,
    pub(super) approved_by: Uuid,
    pub(super) registrant_match: bool,
    pub(super) proof_view_id: Option<Uuid>,
}

/// Persetujuan tersimpan: bukti yang diikat ke proyeksi diambil dari baris ini (review DBA r2 butir 1), waktu
/// persetujuan = jam server (trigger `tg_car_approval_server_time`, KEPUTUSAN-931).
pub(super) struct StoredApproval {
    pub(super) id: Uuid,
    pub(super) verification_id: Uuid,
    pub(super) created_at: OffsetDateTime,
}

pub(super) async fn insert_approval(
    conn: &mut PgConnection,
    a: &NewApproval,
) -> Result<StoredApproval, RepoError> {
    sqlx::query_as!(
        StoredApproval,
        "INSERT INTO app.corporate_access_recovery_approval \
             (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, \
              verified_by, route, outcome, approved_by, registrant_match, proof_view_id) \
         VALUES ($1, $2, $3, $4, coalesce($5, '00000000-0000-0000-0000-000000000000'::uuid), $6, $7, $8, \
                 'confirmed', $9, $10, $11) \
         RETURNING id, verification_id, created_at",
        a.id,
        a.request_id,
        a.corporate_client_id,
        a.requester_account_id,
        a.request_created_by,
        a.verification_id,
        a.verified_by,
        a.route,
        a.approved_by,
        a.registrant_match,
        a.proof_view_id,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)
}

/// Waktu persetujuan permintaan (jam server; bila ada).
pub(super) async fn approved_at(
    conn: &mut PgConnection,
    request_id: Uuid,
) -> Result<Option<OffsetDateTime>, RepoError> {
    sqlx::query_scalar!(
        "SELECT created_at FROM app.corporate_access_recovery_approval WHERE request_id = $1",
        request_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Riwayat status (tanpa catatan).
pub(super) struct HistoryRow {
    pub(super) version: i32,
    pub(super) from_status: Option<String>,
    pub(super) to_status: String,
    pub(super) reason_code: Option<String>,
    pub(super) actor_type: String,
    pub(super) created_at: OffsetDateTime,
}

pub(super) async fn history(
    conn: &mut PgConnection,
    request_id: Uuid,
) -> Result<Vec<HistoryRow>, RepoError> {
    sqlx::query_as!(
        HistoryRow,
        "SELECT version, from_status, to_status, reason_code, actor_type, created_at \
           FROM app.corporate_access_recovery_request_status_event WHERE request_id = $1 ORDER BY version",
        request_id,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(map_db)
}
