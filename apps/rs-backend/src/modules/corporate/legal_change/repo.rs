//! SQL pengajuan perubahan data legal dan penetapan Super Admin oleh Verifikator (CR-054 P2 Bagian B; migrasi
//! `20261209100000_corporate_legal_change`). Hanya modul `corporate` yang memakai tabel ini (module-tables.toml A20).

use foundation::Uuid;
use sqlx::PgConnection;
use time::OffsetDateTime;

/// Data legal dan status perusahaan, dibaca di bawah kunci baris.
pub(super) struct ClientLegalRow {
    pub(super) status: String,
    pub(super) legal_name: String,
    pub(super) nib: String,
    pub(super) npwp: String,
}

/// Mengunci baris perusahaan hidup `client_id` (`FOR UPDATE`): pengajuan, keputusan, dan penetapan Super Admin
/// berurutan. `None` bila tidak ada atau terhapus lunak.
pub(super) async fn lock_client(
    conn: &mut PgConnection,
    client_id: Uuid,
) -> Result<Option<ClientLegalRow>, sqlx::Error> {
    sqlx::query_as!(
        ClientLegalRow,
        "SELECT status, legal_name, nib, npwp FROM app.corporate_client \
         WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        client_id,
    )
    .fetch_optional(conn)
    .await
}

/// Peran keanggotaan hidup `member_id` milik akun `account_id` di perusahaan `client_id`, dikunci `FOR SHARE`
/// (perubahan peran mengunci baris yang sama). `None` bila keanggotaan sudah dicabut.
pub(super) async fn member_role_for_share(
    conn: &mut PgConnection,
    client_id: Uuid,
    member_id: Uuid,
    account_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT member_role FROM app.corporate_member \
         WHERE id = $1 AND account_id = $2 AND corporate_client_id = $3 AND deleted_at IS NULL FOR SHARE",
        member_id,
        account_id,
        client_id,
    )
    .fetch_optional(conn)
    .await
}

/// Ada pengajuan perusahaan `client_id` yang belum diputuskan.
pub(super) async fn open_request_exists(
    conn: &mut PgConnection,
    client_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT EXISTS (SELECT 1 FROM app.corporate_legal_change_request r \
           WHERE r.corporate_client_id = $1 \
             AND NOT EXISTS (SELECT 1 FROM app.corporate_legal_change_decision d WHERE d.request_id = r.id)) \
           AS \"exists!\"",
        client_id,
    )
    .fetch_one(conn)
    .await
}

/// Pengajuan baru (hanya `INSERT`, ADR-004).
pub(super) struct NewRequest<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) corporate_member_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) new_legal_name: Option<&'a str>,
    pub(super) new_nib: Option<&'a str>,
    pub(super) new_npwp: Option<&'a str>,
    pub(super) now: OffsetDateTime,
}

pub(super) async fn insert_request(
    conn: &mut PgConnection,
    r: &NewRequest<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.corporate_legal_change_request \
           (id, created_at, created_by, corporate_member_id, corporate_client_id, new_legal_name, new_nib, new_npwp) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        r.id,
        r.now,
        r.created_by,
        r.corporate_member_id,
        r.corporate_client_id,
        r.new_legal_name,
        r.new_nib,
        r.new_npwp,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Dokumen pendukung pengajuan (hanya `INSERT`).
#[allow(clippy::too_many_arguments)]
pub(super) async fn insert_document(
    conn: &mut PgConnection,
    id: Uuid,
    request_id: Uuid,
    client_id: Uuid,
    kind: &str,
    stored_file_id: Uuid,
    by: Uuid,
    now: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.corporate_legal_change_document \
           (id, created_at, created_by, request_id, corporate_client_id, document_kind, stored_file_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        id,
        now,
        by,
        request_id,
        client_id,
        kind,
        stored_file_id,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Satu pengajuan beserta keputusannya (bila ada).
pub(super) struct RequestRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) created_by: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) new_legal_name: Option<String>,
    pub(super) new_nib: Option<String>,
    pub(super) new_npwp: Option<String>,
    pub(super) decision: Option<String>,
    pub(super) reason_code: Option<String>,
    pub(super) decided_at: Option<OffsetDateTime>,
}

/// Pengajuan terbaru perusahaan `client_id` (terbuka atau terakhir diputuskan); `None` bila belum pernah mengajukan.
pub(super) async fn latest_request(
    conn: &mut PgConnection,
    client_id: Uuid,
) -> Result<Option<RequestRow>, sqlx::Error> {
    sqlx::query_as!(
        RequestRow,
        "SELECT r.id, r.created_at, r.created_by, r.corporate_client_id, r.new_legal_name, r.new_nib, r.new_npwp, \
                d.decision AS \"decision?\", d.reason_code AS \"reason_code?\", d.created_at AS \"decided_at?\" \
           FROM app.corporate_legal_change_request r \
           LEFT JOIN app.corporate_legal_change_decision d ON d.request_id = r.id \
          WHERE r.corporate_client_id = $1 \
          ORDER BY r.created_at DESC, r.id DESC LIMIT 1",
        client_id,
    )
    .fetch_optional(conn)
    .await
}

/// Pengajuan `request_id`; `None` bila tidak ada.
pub(super) async fn request(
    conn: &mut PgConnection,
    request_id: Uuid,
) -> Result<Option<RequestRow>, sqlx::Error> {
    sqlx::query_as!(
        RequestRow,
        "SELECT r.id, r.created_at, r.created_by, r.corporate_client_id, r.new_legal_name, r.new_nib, r.new_npwp, \
                d.decision AS \"decision?\", d.reason_code AS \"reason_code?\", d.created_at AS \"decided_at?\" \
           FROM app.corporate_legal_change_request r \
           LEFT JOIN app.corporate_legal_change_decision d ON d.request_id = r.id \
          WHERE r.id = $1",
        request_id,
    )
    .fetch_optional(conn)
    .await
}

/// Dokumen pengajuan.
pub(super) struct DocumentRow {
    pub(super) document_kind: String,
    pub(super) stored_file_id: Uuid,
}

pub(super) async fn documents(
    conn: &mut PgConnection,
    request_id: Uuid,
) -> Result<Vec<DocumentRow>, sqlx::Error> {
    sqlx::query_as!(
        DocumentRow,
        "SELECT document_kind, stored_file_id FROM app.corporate_legal_change_document \
          WHERE request_id = $1 ORDER BY document_kind",
        request_id,
    )
    .fetch_all(conn)
    .await
}

/// Satu baris antrean Verifikator.
pub(super) struct QueueRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) corporate_client_id: Uuid,
    pub(super) legal_name: String,
    pub(super) changes_legal_name: bool,
    pub(super) changes_nib: bool,
    pub(super) changes_npwp: bool,
}

/// Pengajuan yang belum diputuskan, terlama dulu, setelah posisi `(after_at, after_id)` bila ada. Perusahaan terhapus
/// lunak tidak tampil.
pub(super) async fn queue(
    conn: &mut PgConnection,
    after_at: Option<OffsetDateTime>,
    after_id: Option<Uuid>,
    limit: i64,
) -> Result<Vec<QueueRow>, sqlx::Error> {
    sqlx::query_as!(
        QueueRow,
        "SELECT r.id, r.created_at, r.corporate_client_id, c.legal_name, \
                (r.new_legal_name IS NOT NULL) AS \"changes_legal_name!\", \
                (r.new_nib IS NOT NULL) AS \"changes_nib!\", (r.new_npwp IS NOT NULL) AS \"changes_npwp!\" \
           FROM app.corporate_legal_change_request r \
           JOIN app.corporate_client c ON c.id = r.corporate_client_id AND c.deleted_at IS NULL \
          WHERE NOT EXISTS (SELECT 1 FROM app.corporate_legal_change_decision d WHERE d.request_id = r.id) \
            AND ($1::timestamptz IS NULL OR (r.created_at, r.id) > ($1, $2::uuid)) \
          ORDER BY r.created_at, r.id LIMIT $3",
        after_at,
        after_id,
        limit,
    )
    .fetch_all(conn)
    .await
}

/// Data perusahaan untuk detail Verifikator.
pub(super) struct ClientDetailRow {
    pub(super) legal_name: String,
    pub(super) nib: String,
    pub(super) npwp: String,
    pub(super) status: String,
}

pub(super) async fn client_detail(
    conn: &mut PgConnection,
    client_id: Uuid,
) -> Result<Option<ClientDetailRow>, sqlx::Error> {
    sqlx::query_as!(
        ClientDetailRow,
        "SELECT legal_name, nib, npwp, status FROM app.corporate_client WHERE id = $1 AND deleted_at IS NULL",
        client_id,
    )
    .fetch_optional(conn)
    .await
}

/// NIB `nib` dipakai perusahaan Aktif lain yang belum terhapus (CR-035: NIB unik di antara perusahaan Aktif).
pub(super) async fn nib_used_by_other_active(
    conn: &mut PgConnection,
    client_id: Uuid,
    nib: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT EXISTS (SELECT 1 FROM app.corporate_client \
           WHERE nib = $2 AND id <> $1 AND status = 'active' AND deleted_at IS NULL) AS \"exists!\"",
        client_id,
        nib,
    )
    .fetch_one(conn)
    .await
}

/// Keputusan baru; `ON CONFLICT DO NOTHING` atas UQ `request_id` (keputusan pertama menang). `false` = kalah.
pub(super) struct NewDecision<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) request_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) decision: &'a str,
    pub(super) reason_code: Option<&'a str>,
    pub(super) previous_legal_name: Option<&'a str>,
    pub(super) previous_nib_last4: Option<&'a str>,
    pub(super) previous_npwp_last4: Option<&'a str>,
    pub(super) now: OffsetDateTime,
}

pub(super) async fn insert_decision(
    conn: &mut PgConnection,
    d: &NewDecision<'_>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "INSERT INTO app.corporate_legal_change_decision \
           (id, created_at, created_by, request_id, corporate_client_id, decision, reason_code, previous_legal_name, \
            previous_nib_last4, previous_npwp_last4) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
         ON CONFLICT ON CONSTRAINT uq_corp_legal_chg_dec_request_id DO NOTHING",
        d.id,
        d.now,
        d.created_by,
        d.request_id,
        d.corporate_client_id,
        d.decision,
        d.reason_code,
        d.previous_legal_name,
        d.previous_nib_last4,
        d.previous_npwp_last4,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Mengganti data legal perusahaan Aktif `client_id` (Master, ADR-003: riwayat di baris keputusan). Field `None` tidak
/// diubah. `false` bila perusahaan tidak lagi Aktif.
pub(super) async fn update_client_legal(
    conn: &mut PgConnection,
    client_id: Uuid,
    legal_name: Option<&str>,
    nib: Option<&str>,
    npwp: Option<&str>,
    by: Uuid,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE app.corporate_client \
            SET legal_name = COALESCE($2, legal_name), nib = COALESCE($3, nib), npwp = COALESCE($4, npwp), \
                updated_at = $6, updated_by = $5 \
          WHERE id = $1 AND status = 'active' AND deleted_at IS NULL",
        client_id,
        legal_name,
        nib,
        npwp,
        by,
        now,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Perusahaan hidup ber-NIB `nib` (pencarian tepat Verifikator untuk penetapan Super Admin).
pub(super) struct ClientRef {
    pub(super) id: Uuid,
    pub(super) legal_name: String,
    pub(super) status: String,
}

pub(super) async fn clients_by_nib(
    conn: &mut PgConnection,
    nib: &str,
) -> Result<Vec<ClientRef>, sqlx::Error> {
    sqlx::query_as!(
        ClientRef,
        "SELECT id, legal_name, status FROM app.corporate_client \
          WHERE nib = $1 AND deleted_at IS NULL ORDER BY created_at, id LIMIT 10",
        nib,
    )
    .fetch_all(conn)
    .await
}

/// Perusahaan hidup `client_id`.
pub(super) async fn client_ref(
    conn: &mut PgConnection,
    client_id: Uuid,
) -> Result<Option<ClientRef>, sqlx::Error> {
    sqlx::query_as!(
        ClientRef,
        "SELECT id, legal_name, status FROM app.corporate_client WHERE id = $1 AND deleted_at IS NULL",
        client_id,
    )
    .fetch_optional(conn)
    .await
}

/// Penetapan Super Admin oleh Verifikator (hanya `INSERT`).
pub(super) struct NewAssignment<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) corporate_member_id: Uuid,
    pub(super) account_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) reason_code: &'a str,
    pub(super) evidence_stored_file_id: Uuid,
    pub(super) now: OffsetDateTime,
}

pub(super) async fn insert_assignment(
    conn: &mut PgConnection,
    a: &NewAssignment<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.corporate_super_admin_assignment \
           (id, created_at, created_by, corporate_member_id, account_id, corporate_client_id, reason_code, \
            evidence_stored_file_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        a.id,
        a.now,
        a.created_by,
        a.corporate_member_id,
        a.account_id,
        a.corporate_client_id,
        a.reason_code,
        a.evidence_stored_file_id,
    )
    .execute(conn)
    .await?;
    Ok(())
}
